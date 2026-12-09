use crate::store::{self, AppState, ArcCommandSlice, CommandItem, CommandSummary};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};
use tungstenite::protocol::{Message, Role};
use tungstenite::WebSocket;

type WsClient = WebSocket<Box<dyn tiny_http::ReadWrite + Send>>;

#[derive(Clone)]
pub struct WsHub {
    clients: Arc<Mutex<Vec<WsClient>>>,
}

impl WsHub {
    pub fn new() -> Self {
        Self {
            clients: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn add(&self, client: WsClient) {
        if let Ok(mut list) = self.clients.lock() {
            list.push(client);
        }
    }

    pub fn broadcast(&self, payload: &Value) {
        let msg_text = payload.to_string();
        if let Ok(mut list) = self.clients.lock() {
            list.retain_mut(|client| client.send(Message::Text(msg_text.clone())).is_ok());
        }
    }
}

static HTTP_SERVER: OnceLock<Arc<Server>> = OnceLock::new();

pub fn stop_http_server() {
    if let Some(srv) = HTTP_SERVER.get() {
        srv.unblock();
    }
}

pub fn start_http_server(state: Arc<Mutex<AppState>>, ws_hub: WsHub) {
    let port = { state.lock().unwrap().settings.port };
    thread::spawn(move || {
        let bind_addr = format!("127.0.0.1:{}", port);
        let mut bound = None;
        for _ in 0..30 {
            if let Ok(srv) = Server::http(&bind_addr) {
                bound = Some(Arc::new(srv));
                break;
            }
            thread::sleep(std::time::Duration::from_millis(100));
        }
        let Some(server) = bound else {
            return;
        };
        let _ = HTTP_SERVER.set(Arc::clone(&server));

        for request in server.incoming_requests() {
            let st = Arc::clone(&state);
            let hub = ws_hub.clone();
            thread::spawn(move || {
                handle_request(request, st, hub);
            });
        }
    });
}

fn handle_request(mut req: Request, state: Arc<Mutex<AppState>>, ws_hub: WsHub) {
    if req.url() == "/api/internal/shutdown" && *req.method() == Method::Post {
        if header_value(&req, "origin").is_none() {
            ws_hub.broadcast(&json!({ "type": "daemon.stopping" }));
            store::flush_pending_saves();
            stop_http_server();
            crate::release_instance_guard();
            let _ = req.respond(Response::empty(StatusCode(200)));
            std::process::exit(0);
        }
    }

    let origin = header_value(&req, "origin").unwrap_or_else(|| "*".to_string());
    if !is_allowed_origin(&origin) {
        let _ = send_json(
            req,
            403,
            &origin,
            Some(json!({ "code": "E_FORBIDDEN", "message": "Origin not allowed" })),
        );
        return;
    }

    if *req.method() == Method::Options {
        let _ = send_json(req, 204, &origin, None);
        return;
    }

    let raw_url = req.url().to_string();
    let (path, query) = match raw_url.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_url.as_str(), ""),
    };

    if path == "/ws" {
        handle_ws_upgrade(req, query, state, ws_hub);
        return;
    }

    if *req.method() == Method::Get && !path.starts_with("/api/") {
        serve_embedded_ui(req, path);
        return;
    }

    if path == "/api/health" && *req.method() == Method::Get {
        let auth_header = header_value(&req, "authorization");
        let s = state.lock().unwrap();
        let is_authed = s.is_valid_token(auth_header.as_deref());
        let mut upd = crate::updater::status_json();
        attach_last_update(&mut upd, &s.settings);
        let mut payload = json!({
            "apiVersion": "1.0",
            "daemonVersion": env!("CARGO_PKG_VERSION"),
            "hookActive": !s.settings.paused,
            "paused": s.settings.paused,
            "requiresPairing": s.tokens.is_empty() || !is_authed,
            "versionMismatch": false,
            "elevatedHint": false,
            "update": upd
        });
        if is_authed {
            payload["liveAudio"] = crate::live_chat::diagnostics_json();
            payload["micQuality"] = crate::mic::latest_quality_json();
        }
        let _ = send_json(req, 200, &origin, Some(payload));
        return;
    }

    if path == "/api/pair" && *req.method() == Method::Post {
        let body = read_json_body(&mut req);
        let code = body
            .as_ref()
            .and_then(|b| b.get("code"))
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let mut s = state.lock().unwrap();
        match s.verify_pair_code(code) {
            Ok(token) => {
                let _ = send_json(req, 200, &origin, Some(json!({ "token": token })));
            }
            Err(Some(retry_after)) => {
                let _ = send_json(
                    req,
                    429,
                    &origin,
                    Some(json!({
                        "code": "E_RATE_LIMITED",
                        "retryAfter": retry_after,
                        "message": "Too many attempts"
                    })),
                );
            }
            Err(None) => {
                let _ = send_json(
                    req,
                    401,
                    &origin,
                    Some(json!({
                        "code": "E_UNAUTHORIZED",
                        "message": "Code mismatch"
                    })),
                );
            }
        }
        return;
    }

    let auth_header = header_value(&req, "authorization");
    {
        let s = state.lock().unwrap();
        if !s.is_valid_token(auth_header.as_deref()) {
            let _ = send_json(
                req,
                401,
                &origin,
                Some(json!({ "code": "E_UNAUTHORIZED" })),
            );
            return;
        }
    }

    if path == "/api/commands" && *req.method() == Method::Get {
        let is_summary = query.split('&').any(|kv| kv == "view=summary");
        let s = state.lock().unwrap();
        if is_summary {
            let summaries: Vec<CommandSummary> = s
                .commands
                .iter()
                .map(|c| store::summarize_command(c))
                .collect();
            let _ = send_json(req, 200, &origin, Some(json!({ "commands": summaries })));
        } else {
            let _ = send_json(
                req,
                200,
                &origin,
                Some(json!({ "commands": ArcCommandSlice(&s.commands) })),
            );
        }
        return;
    }

    if path == "/api/commands" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let trigger = body
            .get("trigger")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let text = body
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let enabled = body.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        let group = body
            .get("group")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if !is_valid_trigger(&trigger) {
            let _ = send_json(
                req,
                422,
                &origin,
                Some(json!({
                    "code": "E_VALIDATION",
                    "field": "trigger",
                    "message": "Invalid trigger format"
                })),
            );
            return;
        }
        if text.is_empty() || text.len() > 65536 {
            let _ = send_json(
                req,
                422,
                &origin,
                Some(json!({
                    "code": "E_VALIDATION",
                    "field": "text",
                    "message": "Text is required and must be within limit"
                })),
            );
            return;
        }

        let mut s = state.lock().unwrap();
        if s.has_trigger(&trigger) {
            let _ = send_json(
                req,
                409,
                &origin,
                Some(json!({
                    "code": "E_CONFLICT",
                    "field": "trigger",
                    "message": "Trigger already used"
                })),
            );
            return;
        }

        let now = store::iso_now();
        let item = CommandItem {
            id: store::new_id(),
            trigger,
            text,
            enabled,
            group,
            created_at: now.clone(),
            updated_at: now,
        };
        let saved = s.insert_command(item);
        let summary = store::summarize_command(&saved);
        s.save_commands();
        crate::hook::refresh_hook_snapshot(&s);
        drop(s);

        ws_hub.broadcast(&json!({ "type": "command.upserted", "command": summary }));
        let _ = send_json(req, 201, &origin, Some(json!(saved.as_ref())));
        return;
    }

    if path == "/api/commands/search" && *req.method() == Method::Get {
        let raw_q = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("q="))
            .unwrap_or("");
        let needle = percent_decode(raw_q).trim().to_string();
        if needle.is_empty() {
            let _ = send_json(req, 200, &origin, Some(json!({ "ids": [] })));
            return;
        }
        let needle_lower = needle.to_lowercase();
        let ascii_needle = needle.is_ascii();
        let s = state.lock().unwrap();
        let ids: Vec<&str> = s
            .commands
            .iter()
            .filter(|c| {
                if ascii_needle {
                    contains_ascii_icase(&c.trigger, needle.as_bytes())
                        || c.group
                            .as_deref()
                            .map(|g| contains_ascii_icase(g, needle.as_bytes()))
                            .unwrap_or(false)
                        || contains_ascii_icase(&c.text, needle.as_bytes())
                } else {
                    c.trigger.to_lowercase().contains(&needle_lower)
                        || c.group
                            .as_deref()
                            .map(|g| g.to_lowercase().contains(&needle_lower))
                            .unwrap_or(false)
                        || c.text.to_lowercase().contains(&needle_lower)
                }
            })
            .map(|c| c.id.as_str())
            .collect();
        let _ = send_json(req, 200, &origin, Some(json!({ "ids": ids })));
        return;
    }

    if path == "/api/commands/export" && *req.method() == Method::Get {
        let s = state.lock().unwrap();
        let _ = send_json(
            req,
            200,
            &origin,
            Some(json!({
                "schemaVersion": 1,
                "exportedAt": store::iso_now(),
                "commands": ArcCommandSlice(&s.commands),
                "settings": s.settings
            })),
        );
        return;
    }

    if path == "/api/commands/import" && *req.method() == Method::Post {
        let body = match read_json_body_limit(&mut req, 64 * 1024 * 1024) {
            Ok(Some(v)) => v,
            Ok(None) => json!({}),
            Err(status) => {
                let _ = send_json(
                    req,
                    status,
                    &origin,
                    Some(json!({ "code": "E_TOO_LARGE", "message": "Import file too large" })),
                );
                return;
            }
        };
        let Some(arr) = body.get("commands").and_then(|v| v.as_array()) else {
            let _ = send_json(
                req,
                422,
                &origin,
                Some(json!({ "code": "E_VALIDATION", "message": "Missing commands array" })),
            );
            return;
        };

        let now = store::iso_now();
        let mut raw_list = Vec::with_capacity(arr.len());
        for item in arr {
            let trig = item
                .get("trigger")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let txt = item.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if !is_valid_trigger(trig) || txt.is_empty() || txt.len() > 65536 {
                continue;
            }
            raw_list.push(CommandItem {
                id: store::new_id(),
                trigger: trig.to_string(),
                text: txt.to_string(),
                enabled: item.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                group: item
                    .get("group")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty()),
                created_at: now.clone(),
                updated_at: now.clone(),
            });
        }

        let imported_list = store::dedupe_commands(raw_list);
        let count = imported_list.len();
        {
            let mut s = state.lock().unwrap();
            s.replace_all_commands(imported_list);
            s.save_commands();
            crate::hook::refresh_hook_snapshot(&s);
        }
        ws_hub.broadcast(&json!({ "type": "commands.reset" }));
        let _ = send_json(req, 200, &origin, Some(json!({ "imported": count })));
        return;
    }

    if let Some(id) = path.strip_prefix("/api/commands/") {
        if !id.is_empty() && !id.contains('/') {
            let method = req.method().clone();
            if method == Method::Get {
                let s = state.lock().unwrap();
                if let Some(cmd) = s.get_command_by_id(id) {
                    let _ = send_json(req, 200, &origin, Some(json!(cmd.as_ref())));
                } else {
                    let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
                }
                return;
            }
            if method == Method::Patch {
                let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
                let mut s = state.lock().unwrap();
                let Some(idx) = s.get_index_by_id(id) else {
                    let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
                    return;
                };
                let mut next = (*s.commands[idx]).clone();
                if let Some(new_trig) = body.get("trigger").and_then(|v| v.as_str()) {
                    let trimmed = new_trig.trim();
                    if !is_valid_trigger(trimmed) {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "trigger",
                                "message": "Invalid trigger"
                            })),
                        );
                        return;
                    }
                    if let Some(&other_idx) = s.trigger_index.get(&trimmed.to_ascii_lowercase()) {
                        if other_idx != idx {
                            let _ = send_json(
                                req,
                                409,
                                &origin,
                                Some(json!({
                                    "code": "E_CONFLICT",
                                    "field": "trigger",
                                    "message": "Trigger already used"
                                })),
                            );
                            return;
                        }
                    }
                    next.trigger = trimmed.to_string();
                }
                if let Some(new_txt) = body.get("text").and_then(|v| v.as_str()) {
                    if new_txt.is_empty() || new_txt.len() > 65536 {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "text",
                                "message": "Invalid text"
                            })),
                        );
                        return;
                    }
                    next.text = new_txt.to_string();
                }
                if let Some(en) = body.get("enabled").and_then(|v| v.as_bool()) {
                    next.enabled = en;
                }
                if let Some(grp) = body.get("group").and_then(|v| v.as_str()) {
                    let trimmed = grp.trim();
                    next.group = if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    };
                }
                let prev = Arc::clone(&s.commands[idx]);
                let content_changed = prev.text != next.text || prev.trigger != next.trigger;
                next.updated_at = store::iso_now();
                if content_changed {
                    s.record_command_version(&prev);
                }
                let updated = s.replace_command_at(idx, next);
                let summary = store::summarize_command(&updated);
                s.save_commands();
                crate::hook::refresh_hook_snapshot(&s);
                drop(s);

                ws_hub.broadcast(&json!({ "type": "command.upserted", "command": summary }));
                let _ = send_json(req, 200, &origin, Some(json!(updated.as_ref())));
                return;
            }
            if method == Method::Delete {
                let mut s = state.lock().unwrap();
                let Some(idx) = s.get_index_by_id(id) else {
                    let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
                    return;
                };
                s.remove_command_at(idx);
                s.delete_command_history(id);
                s.save_commands();
                crate::hook::refresh_hook_snapshot(&s);
                drop(s);

                ws_hub.broadcast(&json!({ "type": "command.deleted", "id": id }));
                let _ = send_json(req, 204, &origin, None);
                return;
            }
        } else if let Some(cmd_id) = id.strip_suffix("/history") {
            if !cmd_id.is_empty() && !cmd_id.contains('/') && *req.method() == Method::Get {
                let s = state.lock().unwrap();
                if s.get_command_by_id(cmd_id).is_none() {
                    let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
                    return;
                }
                let versions = s.load_command_history(cmd_id);
                let _ = send_json(req, 200, &origin, Some(json!({ "versions": versions })));
                return;
            }
        } else if let Some((cmd_id, tail)) = id.split_once("/history/") {
            if let Some(rev_str) = tail.strip_suffix("/restore") {
                if !cmd_id.is_empty() && !cmd_id.contains('/') && *req.method() == Method::Post {
                    let Ok(rev) = rev_str.parse::<u64>() else {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "message": "Invalid version number"
                            })),
                        );
                        return;
                    };
                    let mut s = state.lock().unwrap();
                    let Some(idx) = s.get_index_by_id(cmd_id) else {
                        let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
                        return;
                    };
                    let history = s.load_command_history(cmd_id);
                    let Some(target) = history.into_iter().find(|v| v.rev == rev) else {
                        let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
                        return;
                    };
                    let prev = Arc::clone(&s.commands[idx]);
                    if prev.text != target.text {
                        s.record_command_version(&prev);
                    }
                    let mut next = (*prev).clone();
                    next.text = target.text;
                    next.updated_at = store::iso_now();
                    let updated = s.replace_command_at(idx, next);
                    let summary = store::summarize_command(&updated);
                    let versions = s.load_command_history(cmd_id);
                    s.save_commands();
                    crate::hook::refresh_hook_snapshot(&s);
                    drop(s);

                    ws_hub.broadcast(&json!({ "type": "command.upserted", "command": summary }));
                    let _ = send_json(
                        req,
                        200,
                        &origin,
                        Some(json!({
                            "command": updated.as_ref(),
                            "versions": versions
                        })),
                    );
                    return;
                }
            }
        }
    }

    if path == "/api/settings" && *req.method() == Method::Get {
        let s = state.lock().unwrap();
        let mut resp = serde_json::to_value(&s.settings).unwrap_or_else(|_| json!({}));
        if let Some(obj) = resp.as_object_mut() {
            obj.insert("voiceApiKeySet".to_string(), json!(store::has_gemini_api_key()));
        }
        let _ = send_json(req, 200, &origin, Some(resp));
        return;
    }

    if path == "/api/settings" && *req.method() == Method::Patch {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let mut s = state.lock().unwrap();
        let mut restart_required = false;

        if let Some(p) = body.get("port").and_then(|v| v.as_u64()) {
            let port_u16 = p as u16;
            if (1024..=65535).contains(&port_u16) && port_u16 != s.settings.port {
                s.settings.port = port_u16;
                restart_required = true;
            }
        }
        if let Some(term) = body.get("terminator").and_then(|v| v.as_str()) {
            if matches!(term, "space" | "enter" | "tab") {
                s.settings.terminator = term.to_string();
            }
        }
        if let Some(rc) = body.get("restoreClipboard").and_then(|v| v.as_bool()) {
            s.settings.restore_clipboard = rc;
        }
        if let Some(fb) = body.get("injectionFallback").and_then(|v| v.as_str()) {
            s.settings.injection_fallback = fb.to_string();
        }
        if let Some(auto) = body.get("autostart").and_then(|v| v.as_bool()) {
            s.settings.autostart = auto;
            store::sync_autostart(auto);
        }
        if let Some(st) = body.get("statsEnabled").and_then(|v| v.as_bool()) {
            s.settings.stats_enabled = st;
        }
        if let Some(sp) = body.get("suggestPopup").and_then(|v| v.as_bool()) {
            s.settings.suggest_popup = sp;
        }
        if let Some(ak) = body.get("suggestAcceptKey").and_then(|v| v.as_str()) {
            if matches!(ak, "tab" | "enter" | "both") {
                s.settings.suggest_accept_key = ak.to_string();
            }
        }
        if let Some(au) = body.get("autoUpdate").and_then(|v| v.as_bool()) {
            s.settings.auto_update = au;
        }
        if let Some(te) = body.get("translateEnabled").and_then(|v| v.as_bool()) {
            s.settings.translate_enabled = te;
        }
        if let Some(ts) = body.get("translateShortcut").and_then(|v| v.as_str()) {
            match crate::translate::normalize_shortcut(ts) {
                Some(norm) => {
                    if let Some(owner) = shortcut_conflict(
                        &norm,
                        &[
                            (&s.settings.voice_shortcut, "Voice Dictation"),
                            (&s.settings.live_chat_shortcut, "Live Talk"),
                            (&s.settings.live_chat_screen_shortcut, "Live Screen Share"),
                            (&s.settings.paste_file_shortcut, "Paste as File"),
                        ],
                    ) {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "translateShortcut",
                                "message": format!("Shortcut is already used by {}.", owner)
                            })),
                        );
                        return;
                    }
                    s.settings.translate_shortcut = norm;
                }
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "translateShortcut",
                            "message": "Choose a safe shortcut (e.g. Ctrl+Alt+T, Alt+Shift+E, F8, or DoubleCtrlC)."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(lang) = body.get("translateTargetLang").and_then(|v| v.as_str()) {
            let trimmed = lang.trim();
            if crate::translate::is_valid_lang_code(trimmed) && trimmed != "auto" {
                s.settings.translate_target_lang = trimmed.to_string();
            } else {
                let _ = send_json(
                    req,
                    422,
                    &origin,
                    Some(json!({
                        "code": "E_VALIDATION",
                        "field": "translateTargetLang",
                        "message": "Invalid target language code."
                    })),
                );
                return;
            }
        }
        if let Some(mode) = body.get("translateMode").and_then(|v| v.as_str()) {
            if crate::translate::is_valid_mode(mode) {
                s.settings.translate_mode = mode.to_string();
            }
        }
        if let Some(sf) = body.get("translateShowFeedback").and_then(|v| v.as_bool()) {
            s.settings.translate_show_feedback = sf;
        }
        if let Some(ve) = body.get("voiceEnabled").and_then(|v| v.as_bool()) {
            s.settings.voice_enabled = ve;
        }
        if let Some(vs) = body.get("voiceShortcut").and_then(|v| v.as_str()) {
            match crate::voice::normalize_voice_shortcut(vs) {
                Some(norm) => {
                    if let Some(owner) = shortcut_conflict(
                        &norm,
                        &[
                            (&s.settings.translate_shortcut, "Instant Translation"),
                            (&s.settings.live_chat_shortcut, "Live Talk"),
                            (&s.settings.live_chat_screen_shortcut, "Live Screen Share"),
                            (&s.settings.paste_file_shortcut, "Paste as File"),
                        ],
                    ) {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "voiceShortcut",
                                "message": format!("Shortcut is already used by {}.", owner)
                            })),
                        );
                        return;
                    }
                    s.settings.voice_shortcut = norm;
                }
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "voiceShortcut",
                            "message": "Choose a safe chord or function key (e.g. Ctrl+Alt+V, Alt+Shift+V, or F9)."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(tm) = body.get("voiceTriggerMode").and_then(|v| v.as_str()) {
            if crate::voice::is_valid_trigger_mode(tm) {
                s.settings.voice_trigger_mode = tm.to_string();
            }
        }
        if let Some(of) = body.get("voiceOutputFormat").and_then(|v| v.as_str()) {
            if crate::voice::is_valid_output_format(of) {
                s.settings.voice_output_format = of.to_string();
            }
        }
        if let Some(vlang) = body.get("voiceTargetLang").and_then(|v| v.as_str()) {
            let trimmed = vlang.trim();
            if crate::translate::is_valid_lang_code(trimmed) && trimmed != "auto" {
                s.settings.voice_target_lang = trimmed.to_string();
            } else {
                let _ = send_json(
                    req,
                    422,
                    &origin,
                    Some(json!({
                        "code": "E_VALIDATION",
                        "field": "voiceTargetLang",
                        "message": "Invalid target language code."
                    })),
                );
                return;
            }
        }
        if let Some(vm) = body.get("voiceMode").and_then(|v| v.as_str()) {
            if crate::translate::is_valid_mode(vm) {
                s.settings.voice_mode = vm.to_string();
            }
        }
        if let Some(vsf) = body.get("voiceShowFeedback").and_then(|v| v.as_bool()) {
            s.settings.voice_show_feedback = vsf;
        }
        if let Some(vm) = body.get("voiceModel").and_then(|v| v.as_str()) {
            match crate::voice::normalize_model_id(vm) {
                Some(norm) => s.settings.voice_model = norm,
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "voiceModel",
                            "message": "Invalid model ID (use letters, digits, '.', '-', '_')."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(tl) = body.get("voiceThinkingLevel").and_then(|v| v.as_str()) {
            let lower = tl.trim().to_ascii_lowercase();
            if crate::voice::is_valid_thinking_level(&lower) {
                s.settings.voice_thinking_level = lower;
            } else {
                let _ = send_json(
                    req,
                    422,
                    &origin,
                    Some(json!({
                        "code": "E_VALIDATION",
                        "field": "voiceThinkingLevel",
                        "message": "Thinking level must be minimal, low, medium, or high."
                    })),
                );
                return;
            }
        }
        if let Some(temp) = body.get("voiceTemperature").and_then(|v| v.as_f64()) {
            if temp.is_finite() {
                let clamped = temp.clamp(0.0, 1.0);
                s.settings.voice_temperature = ((clamped * 100.0).round() / 100.0) as f32;
            }
        }
        if let Some(cp) = body.get("voiceCustomPrompt").and_then(|v| v.as_str()) {
            s.settings.voice_custom_prompt = crate::voice::sanitize_custom_prompt(cp);
        }
        if let Some(op) = body.get("voiceOverridePrompt").and_then(|v| v.as_bool()) {
            s.settings.voice_override_prompt = op;
        }
        if let Some(rms) = body.get("voiceSilenceRms").and_then(|v| v.as_u64()) {
            s.settings.voice_silence_rms = (rms as u32)
                .clamp(crate::voice::MIN_SILENCE_RMS, crate::voice::MAX_SILENCE_RMS);
        }
        if let Some(pad) = body.get("voiceTailPadMs").and_then(|v| v.as_u64()) {
            s.settings.voice_tail_pad_ms = (pad as u32).min(crate::voice::MAX_TAIL_PAD_MS);
        }
        if let Some(pm) = body.get("voicePauseMedia").and_then(|v| v.as_bool()) {
            s.settings.voice_pause_media = pm;
        }
        if let Some(dev_id) = body.get("voiceDeviceId").and_then(|v| v.as_str()) {
            let trimmed = dev_id.trim();
            if trimmed.len() <= 256 {
                s.settings.voice_device_id = trimmed.to_string();
            }
        }
        if let Some(le) = body.get("liveChatEnabled").and_then(|v| v.as_bool()) {
            s.settings.live_chat_enabled = le;
            if !le {
                crate::live_chat::cancel_active();
            }
        }
        if let Some(ls) = body.get("liveChatShortcut").and_then(|v| v.as_str()) {
            match crate::voice::normalize_voice_shortcut(ls) {
                Some(norm) => {
                    if let Some(owner) = shortcut_conflict(
                        &norm,
                        &[
                            (&s.settings.translate_shortcut, "Instant Translation"),
                            (&s.settings.voice_shortcut, "Voice Dictation"),
                            (&s.settings.live_chat_screen_shortcut, "Live Screen Share"),
                            (&s.settings.paste_file_shortcut, "Paste as File"),
                        ],
                    ) {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "liveChatShortcut",
                                "message": format!("Shortcut is already used by {}.", owner)
                            })),
                        );
                        return;
                    }
                    s.settings.live_chat_shortcut = norm;
                }
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "liveChatShortcut",
                            "message": "Choose a safe chord or function key (e.g. Alt+B, Ctrl+Alt+B, or F7)."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(lss) = body.get("liveChatScreenShortcut").and_then(|v| v.as_str()) {
            match crate::voice::normalize_voice_shortcut(lss) {
                Some(norm) => {
                    if let Some(owner) = shortcut_conflict(
                        &norm,
                        &[
                            (&s.settings.translate_shortcut, "Instant Translation"),
                            (&s.settings.voice_shortcut, "Voice Dictation"),
                            (&s.settings.live_chat_shortcut, "Live Talk"),
                            (&s.settings.paste_file_shortcut, "Paste as File"),
                        ],
                    ) {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "liveChatScreenShortcut",
                                "message": format!("Shortcut is already used by {}.", owner)
                            })),
                        );
                        return;
                    }
                    s.settings.live_chat_screen_shortcut = norm;
                }
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "liveChatScreenShortcut",
                            "message": "Choose a safe chord or function key (e.g. Alt+Shift+S or F6)."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(es) = body.get("liveChatEchoSafe").and_then(|v| v.as_bool()) {
            s.settings.live_chat_echo_safe = es;
        }
        if let Some(lpm) = body.get("liveChatPauseMedia").and_then(|v| v.as_bool()) {
            s.settings.live_chat_pause_media = lpm;
        }
        if let Some(sec) = body.get("liveChatScreenMaxSec").and_then(|v| v.as_u64()) {
            s.settings.live_chat_screen_max_sec = (sec as u32).clamp(
                crate::live_chat::MIN_SCREEN_MAX_SEC,
                crate::live_chat::MAX_SCREEN_MAX_SEC,
            );
        }
        if let Some(lv) = body.get("liveChatVoice").and_then(|v| v.as_str()) {
            match crate::live_chat::normalize_voice_name(lv) {
                Some(norm) => s.settings.live_chat_voice = norm,
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "liveChatVoice",
                            "message": "Invalid voice name (use letters, digits, '-' or '_')."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(ss) = body.get("soundStyle").and_then(|v| v.as_str()) {
            if crate::sound::is_valid_style(ss) {
                s.settings.sound_style = ss.to_string();
            }
        }
        if let Some(sv) = body.get("soundVolume").and_then(|v| v.as_u64()) {
            s.settings.sound_volume = (sv as u32).min(100);
        }
        if let Some(sc) = body.get("soundScope").and_then(|v| v.as_str()) {
            if crate::sound::is_valid_scope(sc) {
                s.settings.sound_scope = sc.to_string();
            }
        }
        if let Some(pe) = body.get("pasteFileEnabled").and_then(|v| v.as_bool()) {
            s.settings.paste_file_enabled = pe;
        }
        if let Some(ps) = body.get("pasteFileShortcut").and_then(|v| v.as_str()) {
            match crate::paste_file::normalize_shortcut(ps) {
                Some(norm) => {
                    if let Some(owner) = shortcut_conflict(
                        &norm,
                        &[
                            (&s.settings.translate_shortcut, "Instant Translation"),
                            (&s.settings.voice_shortcut, "Voice Dictation"),
                            (&s.settings.live_chat_shortcut, "Live Talk"),
                            (&s.settings.live_chat_screen_shortcut, "Live Screen Share"),
                        ],
                    ) {
                        let _ = send_json(
                            req,
                            422,
                            &origin,
                            Some(json!({
                                "code": "E_VALIDATION",
                                "field": "pasteFileShortcut",
                                "message": format!("Shortcut is already used by {}.", owner)
                            })),
                        );
                        return;
                    }
                    s.settings.paste_file_shortcut = norm;
                }
                None => {
                    let _ = send_json(
                        req,
                        422,
                        &origin,
                        Some(json!({
                            "code": "E_VALIDATION",
                            "field": "pasteFileShortcut",
                            "message": "Choose a safe chord or function key (e.g. Alt+Shift+V, Ctrl+Shift+V, or F10)."
                        })),
                    );
                    return;
                }
            }
        }
        if let Some(pfb) = body.get("pasteFileFallback").and_then(|v| v.as_str()) {
            if crate::paste_file::is_valid_fallback(pfb) {
                s.settings.paste_file_fallback = pfb.to_string();
            }
        }
        if let Some(hours) = body.get("pasteFileRetentionHours").and_then(|v| v.as_u64()) {
            s.settings.paste_file_retention_hours = (hours as u32).clamp(
                crate::paste_file::MIN_RETENTION_HOURS,
                crate::paste_file::MAX_RETENTION_HOURS,
            );
        }

        s.save_settings();
        crate::hook::refresh_hook_snapshot(&s);
        crate::sound::refresh_sound_config(
            &s.settings.sound_style,
            s.settings.sound_volume,
            &s.settings.sound_scope,
        );
        let mut resp = serde_json::to_value(&s.settings).unwrap_or_else(|_| json!({}));
        if let Some(obj) = resp.as_object_mut() {
            obj.insert("restartRequired".to_string(), json!(restart_required));
            obj.insert("voiceApiKeySet".to_string(), json!(store::has_gemini_api_key()));
        }
        let _ = send_json(req, 200, &origin, Some(resp));
        if restart_required {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(400));
                crate::restart_daemon();
            });
        }
        return;
    }

    if path == "/api/hook/pause" && *req.method() == Method::Post {
        crate::live_chat::cancel_active();
        {
            let mut s = state.lock().unwrap();
            s.settings.paused = true;
            s.save_settings();
            crate::hook::refresh_hook_snapshot(&s);
        }
        ws_hub.broadcast(&json!({ "type": "hook.state", "paused": true }));
        let _ = send_json(req, 200, &origin, Some(json!({ "paused": true })));
        return;
    }

    if path == "/api/hook/resume" && *req.method() == Method::Post {
        {
            let mut s = state.lock().unwrap();
            s.settings.paused = false;
            s.save_settings();
            crate::hook::refresh_hook_snapshot(&s);
        }
        ws_hub.broadcast(&json!({ "type": "hook.state", "paused": false }));
        let _ = send_json(req, 200, &origin, Some(json!({ "paused": false })));
        return;
    }

    if path == "/api/pair/revoke-all" && *req.method() == Method::Post {
        let mut s = state.lock().unwrap();
        s.tokens.clear();
        s.save_tokens();
        let _ = send_json(req, 204, &origin, None);
        return;
    }

    if path == "/api/update/check" && *req.method() == Method::Post {
        let auto = state.lock().unwrap().settings.auto_update;
        let mut status = crate::updater::check_now_sync();
        if auto && status.get("availableVersion").and_then(|v| v.as_str()).is_some() {
            crate::updater::trigger_install();
        }
        {
            let s = state.lock().unwrap();
            attach_last_update(&mut status, &s.settings);
        }
        let _ = send_json(req, 200, &origin, Some(status));
        return;
    }

    if path == "/api/update/install" && *req.method() == Method::Post {
        crate::updater::trigger_install();
        let mut status = crate::updater::status_json();
        {
            let s = state.lock().unwrap();
            attach_last_update(&mut status, &s.settings);
        }
        let _ = send_json(req, 200, &origin, Some(status));
        return;
    }

    if path == "/api/translate/test" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let text = body
            .get("text")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let default_to = {
            let s = state.lock().unwrap();
            s.settings.translate_target_lang.clone()
        };
        let to = body
            .get("to")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(&default_to);
        let from = body
            .get("from")
            .and_then(|v| v.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");

        match crate::translate::translate_text_sync(text, from, to) {
            Ok(res) => {
                let _ = send_json(
                    req,
                    200,
                    &origin,
                    Some(json!({
                        "translatedText": res.translated_text,
                        "from": res.from,
                        "to": res.to,
                        "cached": res.cached,
                        "latencyMs": res.latency_ms,
                    })),
                );
            }
            Err(msg) => {
                let status = if msg.starts_with("Rate limited") {
                    429
                } else if msg.contains("characters") || msg.starts_with("No text") || msg.starts_with("Invalid") {
                    422
                } else {
                    502
                };
                let _ = send_json(
                    req,
                    status,
                    &origin,
                    Some(json!({ "code": "E_TRANSLATE", "message": msg })),
                );
            }
        }
        return;
    }

    if path == "/api/translate/recording" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let active = body
            .get("active")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        crate::hook::set_recording_shortcut(active);
        let _ = send_json(req, 204, &origin, None);
        return;
    }

    if path == "/api/voice/key" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let key = body.get("apiKey").and_then(|v| v.as_str()).unwrap_or("");
        if key.len() > 256 {
            let _ = send_json(
                req,
                422,
                &origin,
                Some(json!({ "code": "E_VALIDATION", "message": "Invalid API key length" })),
            );
            return;
        }
        match store::save_gemini_api_key(key) {
            Ok(()) => {
                let _ = send_json(
                    req,
                    200,
                    &origin,
                    Some(json!({ "voiceApiKeySet": store::has_gemini_api_key() })),
                );
            }
            Err(msg) => {
                let _ = send_json(
                    req,
                    500,
                    &origin,
                    Some(json!({ "code": "E_INTERNAL", "message": msg })),
                );
            }
        }
        return;
    }

    if path == "/api/voice/devices" && *req.method() == Method::Get {
        let devices: Vec<Value> = crate::mic::list_input_devices()
            .into_iter()
            .map(|d| d.to_json())
            .collect();
        let _ = send_json(req, 200, &origin, Some(json!({ "devices": devices })));
        return;
    }

    if path == "/api/voice/mic-check" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let (default_dev, min_rms) = {
            let s = state.lock().unwrap();
            (s.settings.voice_device_id.clone(), s.settings.voice_silence_rms)
        };
        let requested_dev = body
            .get("deviceId")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .unwrap_or(default_dev);
        let dev_opt = if requested_dev.is_empty() {
            None
        } else {
            Some(requested_dev)
        };
        match crate::mic::test_mic_quality_sync(dev_opt.as_deref(), min_rms) {
            Ok(result) => {
                let _ = send_json(req, 200, &origin, Some(result));
            }
            Err(msg) => {
                let status = if msg.starts_with("Stop active") || msg.contains("already running") {
                    409
                } else {
                    502
                };
                let _ = send_json(
                    req,
                    status,
                    &origin,
                    Some(json!({ "code": "E_MIC", "message": msg })),
                );
            }
        }
        return;
    }

    if path == "/api/voice/test" && *req.method() == Method::Post {
        match crate::voice::test_connection_sync() {
            Ok((model, ms)) => {
                let _ = send_json(
                    req,
                    200,
                    &origin,
                    Some(json!({
                        "ok": true,
                        "model": model,
                        "latencyMs": ms,
                    })),
                );
            }
            Err(msg) => {
                let status = if msg.starts_with("No Gemini API key") {
                    422
                } else if msg.starts_with("Rate limited") {
                    429
                } else {
                    502
                };
                let _ = send_json(
                    req,
                    status,
                    &origin,
                    Some(json!({ "code": "E_VOICE", "message": msg })),
                );
            }
        }
        return;
    }

    if path == "/api/sound/preview" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let cue_name = body
            .get("cue")
            .and_then(|v| v.as_str())
            .unwrap_or("live_start");
        let Some(cue) = crate::sound::parse_cue(cue_name) else {
            let _ = send_json(
                req,
                422,
                &origin,
                Some(json!({ "code": "E_VALIDATION", "message": "Unknown sound cue." })),
            );
            return;
        };
        crate::sound::preview(cue);
        let _ = send_json(req, 200, &origin, Some(json!({ "ok": true })));
        return;
    }

    if path == "/api/live/diagnostics" && *req.method() == Method::Get {
        let _ = send_json(
            req,
            200,
            &origin,
            Some(crate::live_chat::diagnostics_json()),
        );
        return;
    }

    if path == "/api/live/voice-preview" && *req.method() == Method::Post {
        let body = read_json_body(&mut req).unwrap_or_else(|| json!({}));
        let requested_voice = body.get("voice").and_then(|v| v.as_str());
        match crate::live_chat::preview_voice_sync(requested_voice) {
            Ok((voice, cached)) => {
                let _ = send_json(
                    req,
                    200,
                    &origin,
                    Some(json!({
                        "ok": true,
                        "voice": voice,
                        "cached": cached,
                    })),
                );
            }
            Err(msg) => {
                let status = if msg.starts_with("Wait") || msg.contains("Rate") {
                    429
                } else if msg.starts_with("End active") {
                    409
                } else if msg.starts_with("No Gemini") || msg.starts_with("Invalid") {
                    422
                } else {
                    502
                };
                let _ = send_json(
                    req,
                    status,
                    &origin,
                    Some(json!({ "code": "E_LIVE_VOICE", "message": msg })),
                );
            }
        }
        return;
    }

    if path == "/api/daemon/restart" && *req.method() == Method::Post {
        let _ = send_json(req, 200, &origin, Some(json!({ "restarting": true })));
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            crate::restart_daemon();
        });
        return;
    }

    let _ = send_json(req, 404, &origin, Some(json!({ "code": "E_NOT_FOUND" })));
}

fn attach_last_update(val: &mut Value, settings: &store::Settings) {
    if let Some(obj) = val.as_object_mut() {
        if let Some(ref v) = settings.last_updated_version {
            obj.insert("lastUpdatedVersion".to_string(), json!(v));
        }
        if let Some(ref f) = settings.last_updated_from {
            obj.insert("lastUpdatedFrom".to_string(), json!(f));
        }
        if let Some(ref t) = settings.last_updated_at {
            obj.insert("lastUpdatedAt".to_string(), json!(t));
        }
    }
}

fn shortcut_conflict<'a>(candidate: &str, others: &[(&str, &'a str)]) -> Option<&'a str> {
    others
        .iter()
        .find(|(existing, _)| existing.eq_ignore_ascii_case(candidate))
        .map(|(_, owner)| *owner)
}

fn handle_ws_upgrade(req: Request, query: &str, state: Arc<Mutex<AppState>>, ws_hub: WsHub) {
    let token_param = query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        if k == "token" {
            Some(v)
        } else {
            None
        }
    });

    if let Some(tok) = token_param {
        let s = state.lock().unwrap();
        if !s.tokens.is_empty() && !s.is_valid_raw_token(tok) {
            return;
        }
    }

    let Some(ws_key) = header_value(&req, "sec-websocket-key") else {
        return;
    };
    let accept_val = compute_ws_accept(&ws_key);
    let response = Response::empty(StatusCode(101))
        .with_header(Header::from_bytes(&b"Upgrade"[..], &b"websocket"[..]).unwrap())
        .with_header(Header::from_bytes(&b"Connection"[..], &b"Upgrade"[..]).unwrap())
        .with_header(
            Header::from_bytes(&b"Sec-WebSocket-Accept"[..], accept_val.as_bytes()).unwrap(),
        );

    let stream = req.upgrade("websocket", response);
    let ws = WebSocket::from_raw_socket(stream, Role::Server, None);
    ws_hub.add(ws);
}

fn is_valid_trigger(trigger: &str) -> bool {
    let bytes = trigger.as_bytes();
    if bytes.len() < 2 || bytes.len() > 32 || bytes[0] != b'@' {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

fn is_allowed_origin(origin: &str) -> bool {
    origin == "*"
        || origin == "https://mentions.umer.ai"
        || origin == "https://mentions-but.pages.dev"
        || origin == "https://mentions-blond.vercel.app"
        || origin == "https://mentions.pages.dev"
        || origin.ends_with(".umer.ai")
        || origin.starts_with("http://127.0.0.1")
        || origin.starts_with("http://localhost")
}

fn header_value(req: &Request, name: &'static str) -> Option<String> {
    req.headers()
        .iter()
        .find(|h| h.field.equiv(name))
        .map(|h| h.value.as_str().to_string())
}

fn read_json_body(req: &mut Request) -> Option<Value> {
    read_json_body_limit(req, 512 * 1024).ok().flatten()
}

fn read_json_body_limit(req: &mut Request, max_bytes: u64) -> Result<Option<Value>, u16> {
    let mut buf = String::new();
    if req
        .as_reader()
        .take(max_bytes + 1)
        .read_to_string(&mut buf)
        .is_err()
    {
        return Ok(None);
    }
    if buf.len() as u64 > max_bytes {
        return Err(413);
    }
    if buf.trim().is_empty() {
        return Ok(None);
    }
    Ok(serde_json::from_str(&buf).ok())
}

fn contains_ascii_icase(haystack: &str, needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    let bytes = haystack.as_bytes();
    if needle.len() > bytes.len() {
        return false;
    }
    bytes.windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle))
}

fn percent_decode(input: &str) -> String {
    let mut bytes = Vec::with_capacity(input.len());
    let raw = input.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'+' {
            bytes.push(b' ');
            i += 1;
        } else if raw[i] == b'%' && i + 2 < raw.len() {
            if let (Some(hi), Some(lo)) = (hex_val(raw[i + 1]), hex_val(raw[i + 2])) {
                bytes.push((hi << 4) | lo);
                i += 3;
                continue;
            }
            bytes.push(raw[i]);
            i += 1;
        } else {
            bytes.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn send_json(
    req: Request,
    status: u16,
    origin: &str,
    body: Option<Value>,
) -> std::io::Result<()> {
    let allow_origin = if origin == "*" {
        "*"
    } else {
        origin
    };

    let req_headers = header_value(&req, "access-control-request-headers")
        .unwrap_or_else(|| "authorization, content-type".to_string());

    let mut headers = vec![
        Header::from_bytes(&b"Access-Control-Allow-Origin"[..], allow_origin.as_bytes()).unwrap(),
        Header::from_bytes(&b"Access-Control-Allow-Headers"[..], req_headers.as_bytes()).unwrap(),
        Header::from_bytes(
            &b"Access-Control-Allow-Methods"[..],
            &b"GET, POST, PATCH, DELETE, OPTIONS"[..],
        )
        .unwrap(),
        Header::from_bytes(&b"Access-Control-Allow-Private-Network"[..], &b"true"[..]).unwrap(),
        Header::from_bytes(&b"Access-Control-Max-Age"[..], &b"86400"[..]).unwrap(),
    ];

    if let Some(val) = body {
        let data = val.to_string().into_bytes();
        headers.push(
            Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap(),
        );
        let resp = Response::new(
            StatusCode(status),
            headers,
            std::io::Cursor::new(data.clone()),
            Some(data.len()),
            None,
        );
        req.respond(resp)
    } else {
        let resp = Response::new(
            StatusCode(status),
            headers,
            std::io::Cursor::new(Vec::new()),
            Some(0),
            None,
        );
        req.respond(resp)
    }
}

fn serve_embedded_ui(req: Request, path: &str) {
    let (content_type, bytes): (&[u8], &[u8]) = match path {
        "/favicon.ico" => (&b"image/png"[..], include_bytes!("../assets/mentions_icon.png")),
        "/assets/mentions_icon.png" => (&b"image/png"[..], include_bytes!("../assets/mentions_icon.png")),
        "/assets/mentions_logo.png" => (&b"image/png"[..], include_bytes!("../assets/mentions_logo.png")),
        "/404.html" => (&b"text/html; charset=utf-8"[..], include_bytes!("../404.html")),
        "/assets/icons.svg" => (&b"image/svg+xml"[..], include_bytes!("../assets/icons.svg")),
        "/assets/css/tokens.css" => (&b"text/css; charset=utf-8"[..], include_bytes!("../assets/css/tokens.css")),
        "/assets/css/reset.css" => (&b"text/css; charset=utf-8"[..], include_bytes!("../assets/css/reset.css")),
        "/assets/css/base.css" => (&b"text/css; charset=utf-8"[..], include_bytes!("../assets/css/base.css")),
        "/assets/css/layout.css" => (&b"text/css; charset=utf-8"[..], include_bytes!("../assets/css/layout.css")),
        "/assets/css/components.css" => (&b"text/css; charset=utf-8"[..], include_bytes!("../assets/css/components.css")),
        "/assets/css/screens.css" => (&b"text/css; charset=utf-8"[..], include_bytes!("../assets/css/screens.css")),
        "/assets/js/main.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/main.js")),
        "/assets/js/router.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/router.js")),
        "/assets/js/a11y.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/a11y.js")),
        "/assets/js/dom.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/dom.js")),
        "/assets/js/ui.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/ui.js")),
        "/assets/js/api.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/api.js")),
        "/assets/js/ws.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/ws.js")),
        "/assets/js/store.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/store.js")),
        "/assets/js/screens/commands.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/screens/commands.js")),
        "/assets/js/screens/editor.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/screens/editor.js")),
        "/assets/js/screens/notfound.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/screens/notfound.js")),
        "/assets/js/screens/pair.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/screens/pair.js")),
        "/assets/js/screens/settings.js" => (&b"application/javascript; charset=utf-8"[..], include_bytes!("../assets/js/screens/settings.js")),
        _ if path.starts_with("/assets/") => {
            let resp = Response::new(
                StatusCode(404),
                vec![],
                std::io::Cursor::new(Vec::new()),
                Some(0),
                None,
            );
            let _ = req.respond(resp);
            return;
        }
        _ => (&b"text/html; charset=utf-8"[..], include_bytes!("../index.html")),
    };

    let headers = vec![
        Header::from_bytes(&b"Content-Type"[..], content_type).unwrap(),
        Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]).unwrap(),
        Header::from_bytes(&b"X-Frame-Options"[..], &b"DENY"[..]).unwrap(),
    ];
    let data = bytes.to_vec();
    let resp = Response::new(
        StatusCode(200),
        headers,
        std::io::Cursor::new(data.clone()),
        Some(data.len()),
        None,
    );
    let _ = req.respond(resp);
}

fn compute_ws_accept(key: &str) -> String {
    let mut input = key.trim().as_bytes().to_vec();
    input.extend_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    let digest = sha1_digest(&input);
    base64_encode(&digest)
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x67452301;
    let mut h1: u32 = 0xEFCDAB89;
    let mut h2: u32 = 0x98BADCFE;
    let mut h3: u32 = 0x10325476;
    let mut h4: u32 = 0xC3D2E1F0;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for i in 0..80 {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(w[i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;

        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(windows)]
pub(crate) fn base64_decode(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((input.len() / 4) * 3);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    out
}