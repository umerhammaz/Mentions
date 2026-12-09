import { h, useIcon } from "../dom.js";
import { state, set, tokenClear } from "../store.js";
import { request, ApiError, getPort, setPort, probeHealth } from "../api.js";
import { route } from "../router.js";
import { toast, confirmDialog } from "../ui.js";
import { announce, formatDate, formatDateTime } from "../a11y.js";

const DOWNLOAD_URL = "https://github.com/umerhammaz/Mentions/releases/latest/download/mentions-daemon.exe";
const TRANSLATE_SHORTCUT_PRESETS = [
  { id: "Ctrl+Alt+T", label: "Ctrl + Alt + T" },
  { id: "Alt+Shift+E", label: "Alt + Shift + E" },
  { id: "Ctrl+Shift+E", label: "Ctrl + Shift + E" },
  { id: "F8", label: "F8" },
  { id: "Mouse4", label: "Mouse 4 (Back)" },
  { id: "Mouse5", label: "Mouse 5 (Forward)" },
  { id: "DoubleCtrlC", label: "Double-tap Ctrl + C" },
];
const VOICE_SHORTCUT_PRESETS = [
  { id: "Ctrl+Alt+V", label: "Ctrl + Alt + V" },
  { id: "Alt+Shift+V", label: "Alt + Shift + V" },
  { id: "Ctrl+Shift+V", label: "Ctrl + Shift + V" },
  { id: "F9", label: "F9" },
  { id: "F10", label: "F10" },
  { id: "Mouse4", label: "Mouse 4 (Back)" },
  { id: "Mouse5", label: "Mouse 5 (Forward)" },
];
const PASTE_FILE_SHORTCUT_PRESETS = [
  { id: "Alt+Shift+V", label: "Alt + Shift + V" },
  { id: "Ctrl+Shift+V", label: "Ctrl + Shift + V" },
  { id: "Alt+V", label: "Alt + V" },
  { id: "F10", label: "F10" },
  { id: "Mouse4", label: "Mouse 4 (Back)" },
  { id: "Mouse5", label: "Mouse 5 (Forward)" },
];
const LIVE_CHAT_SHORTCUT_PRESETS = [
  { id: "Alt+B", label: "Alt + B" },
  { id: "Ctrl+Alt+B", label: "Ctrl + Alt + B" },
  { id: "Alt+Shift+B", label: "Alt + Shift + B" },
  { id: "F7", label: "F7" },
  { id: "Mouse4", label: "Mouse 4 (Back)" },
  { id: "Mouse5", label: "Mouse 5 (Forward)" },
];
const LIVE_CHAT_SCREEN_SHORTCUT_PRESETS = [
  { id: "Alt+Shift+S", label: "Alt + Shift + S" },
  { id: "Ctrl+Alt+S", label: "Ctrl + Alt + S" },
  { id: "Alt+S", label: "Alt + S" },
  { id: "F6", label: "F6" },
  { id: "Mouse4", label: "Mouse 4 (Back)" },
  { id: "Mouse5", label: "Mouse 5 (Forward)" },
];
const LIVE_CHAT_VOICES = [
  { id: "Puck", label: "Puck — Upbeat (Male · Default)" },
  { id: "Zephyr", label: "Zephyr — Bright (Female)" },
  { id: "Kore", label: "Kore — Firm (Female)" },
  { id: "Aoede", label: "Aoede — Breezy (Female)" },
  { id: "Charon", label: "Charon — Informative (Male)" },
  { id: "Fenrir", label: "Fenrir — Excitable (Male)" },
  { id: "Orus", label: "Orus — Firm (Male)" },
  { id: "Leda", label: "Leda — Youthful (Female)" },
  { id: "Achernar", label: "Achernar — Soft (Female)" },
  { id: "Achird", label: "Achird — Friendly (Male)" },
  { id: "Algenib", label: "Algenib — Gravelly (Male)" },
  { id: "Algieba", label: "Algieba — Smooth (Male)" },
  { id: "Alnilam", label: "Alnilam — Firm (Male)" },
  { id: "Autonoe", label: "Autonoe — Bright (Female)" },
  { id: "Callirrhoe", label: "Callirrhoe — Easy-going (Female)" },
  { id: "Despina", label: "Despina — Smooth (Female)" },
  { id: "Enceladus", label: "Enceladus — Breathy (Male)" },
  { id: "Erinome", label: "Erinome — Clear (Female)" },
  { id: "Gacrux", label: "Gacrux — Mature (Female)" },
  { id: "Iapetus", label: "Iapetus — Clear (Male)" },
  { id: "Laomedeia", label: "Laomedeia — Upbeat (Female)" },
  { id: "Pulcherrima", label: "Pulcherrima — Forward (Female)" },
  { id: "Rasalgethi", label: "Rasalgethi — Informative (Male)" },
  { id: "Sadachbia", label: "Sadachbia — Lively (Male)" },
  { id: "Sadaltager", label: "Sadaltager — Knowledgeable (Male)" },
  { id: "Schedar", label: "Schedar — Even (Male)" },
  { id: "Sulafat", label: "Sulafat — Warm (Female)" },
  { id: "Umbriel", label: "Umbriel — Easy-going (Male)" },
  { id: "Vindemiatrix", label: "Vindemiatrix — Gentle (Female)" },
  { id: "Zubenelgenubi", label: "Zubenelgenubi — Casual (Male)" },
];
const VOICE_MODEL_PRESETS = [
  { id: "gemini-4-live", label: "gemini-4-live (Recommended)" },
  { id: "gemini-3.8-live", label: "gemini-3.8-live" },
];
const VOICE_PROMPT_PRESETS = [
  { label: "Default", text: "" },
  {
    label: "Dev / Tech",
    text: "Preserve camelCase, snake_case, CLI flags, API endpoints, file paths, and software names verbatim. Format code terms cleanly.",
  },
  {
    label: "Clean Formal",
    text: "Remove filler words (matlab, yani, basically, um, like) and output crisp, concise, professional punctuation.",
  },
];
const VOICE_ADVANCED_DEFAULTS = {
  voiceModel: "gemini-4-live",
  voiceThinkingLevel: "minimal",
  voiceTemperature: 0.1,
  voiceCustomPrompt: "",
  voiceOverridePrompt: false,
  voiceSilenceRms: 140,
  voiceTailPadMs: 180,
};

function isNewerVersion(remote, local) {
  const parse = (v) =>
    String(v || "")
      .trim()
      .replace(/^v/i, "")
      .split(/[-+]/)[0]
      .split(".")
      .map((n) => parseInt(n, 10) || 0);
  const r = parse(remote);
  const l = parse(local);
  for (let i = 0; i < 3; i++) {
    const a = r[i] || 0;
    const b = l[i] || 0;
    if (a !== b) return a > b;
  }
  return false;
}
const TARGET_LANGS = [
  { id: "en", label: "English (en)" },
  { id: "ur", label: "Urdu (ur)" },
  { id: "ar", label: "Arabic (ar)" },
  { id: "es", label: "Spanish (es)" },
  { id: "fr", label: "French (fr)" },
  { id: "de", label: "German (de)" },
  { id: "hi", label: "Hindi (hi)" },
  { id: "zh-CN", label: "Chinese Simplified (zh-CN)" },
  { id: "tr", label: "Turkish (tr)" },
  { id: "pt", label: "Portuguese (pt)" },
  { id: "ru", label: "Russian (ru)" },
  { id: "ja", label: "Japanese (ja)" },
];

function formatShortcutLabel(raw) {
  if (!raw) return "Ctrl + Alt + T";
  if (raw === "DoubleCtrlC") return "Double-tap Ctrl + C";
  return raw
    .split("+")
    .map((p) => p.replace(/^Mouse([3-5])$/, "Mouse $1"))
    .join(" + ");
}

function isModifierKeyEvent(e) {
  return (
    ["Control", "Alt", "AltGraph", "Shift", "Meta", "OS"].includes(e.key) ||
    /^(Control|Alt|Shift|Meta)(Left|Right)$/.test(e.code || "")
  );
}

function keyEventToShortcut(e) {
  const code = e.code || "";
  let key = null;
  if (/^Key([A-Z])$/.test(code)) key = code.slice(3);
  else if (/^Digit([0-9])$/.test(code)) key = code.slice(5);
  else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) key = code;
  else if (code === "Space") key = "Space";
  else if (code === "Pause") key = "Pause";
  else if (code === "Insert") key = "Insert";
  else if (code === "Delete") key = "Delete";
  if (!key) return null;

  const isFn = /^F([1-9]|1[0-9]|2[0-4])$/.test(key) || key === "Pause";
  if (!isFn && !e.ctrlKey && !e.altKey && !e.metaKey) {
    return { error: "Include Ctrl or Alt (plain Shift + letter would break capital typing)." };
  }
  if (e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey && ["A", "C", "V", "X", "Z"].includes(key)) {
    return { error: `Ctrl + ${key} is reserved for standard editing.` };
  }
  const parts = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Win");
  parts.push(key);
  return { value: parts.join("+") };
}

function mouseEventToShortcut(e) {
  const map = { 1: "Mouse3", 3: "Mouse4", 4: "Mouse5" };
  const btn = map[e.button];
  if (!btn) return null;
  const parts = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Win");
  parts.push(btn);
  return { value: parts.join("+") };
}

function blockAuxMouseNav(durationMs = 350) {
  const block = (ev) => {
    if (ev.button === 1 || ev.button === 3 || ev.button === 4) {
      ev.preventDefault();
      ev.stopPropagation();
    }
  };
  window.addEventListener("mouseup", block, true);
  window.addEventListener("auxclick", block, true);
  setTimeout(() => {
    window.removeEventListener("mouseup", block, true);
    window.removeEventListener("auxclick", block, true);
  }, durationMs);
}

const screen = {
  title: "Settings",
  async mount({ root }) {
    const container = h("section", { class: "settings", "aria-labelledby": "settings-h" });
    root.replaceChildren(container);

    let settings = null;
    let loadErr = null;
    try {
      settings = await request("/api/settings");
      if (settings) set("settings", settings);
    } catch (err) {
      loadErr = err;
      settings = state.settings || {
        port: getPort(),
        terminator: "space",
        restoreClipboard: true,
        injectionFallback: "clipboard",
        autostart: false,
        statsEnabled: false,
        translateEnabled: true,
        translateShortcut: "Ctrl+Alt+T",
        translateTargetLang: "en",
        translateMode: "smart",
        translateShowFeedback: true,
        voiceEnabled: true,
        voiceShortcut: "Ctrl+Alt+V",
        voiceTriggerMode: "smart",
        voiceOutputFormat: "english",
        voiceTargetLang: "en",
        voiceMode: "smart",
        voiceShowFeedback: true,
        voicePauseMedia: true,
        voiceDeviceId: "",
        voiceApiKeySet: false,
        ...VOICE_ADVANCED_DEFAULTS,
        liveChatEnabled: true,
        liveChatShortcut: "Alt+B",
        liveChatScreenShortcut: "Alt+Shift+S",
        liveChatEchoSafe: true,
        liveChatPauseMedia: true,
        liveChatScreenMaxSec: 90,
        liveChatVoice: "Puck",
        soundStyle: "metallic",
        soundVolume: 65,
        soundScope: "voice_live",
        pasteFileEnabled: true,
        pasteFileShortcut: "Alt+Shift+V",
        pasteFileFallback: "atpath",
        pasteFileRetentionHours: 24,
      };
    }

    const cards = new Map();
    const savedAt = {};

    function card(id, title, bodyFn) {
      const status = h("span", { class: "settings__status", role: "status" }, savedAt[id] ? `Saved ${formatDate(savedAt[id])}` : "");
      const body = bodyFn(status);
      cards.set(
        id,
        h("div", { class: "settings__card", id },
          h("header", { class: "settings__section-head" },
            h("h2", { class: "t-title" }, title),
            status
          ),
          ...body
        )
      );
    }

    async function save(patch, sectionId, statusEl) {
      try {
        const result = await request("/api/settings", { method: "PATCH", body: patch });
        if (result) set("settings", result);
        savedAt[sectionId] = new Date().toISOString();
        if (statusEl) statusEl.textContent = "Saved";
        announce("Settings saved.");
        return result;
      } catch (err) {
        const msg = err instanceof ApiError && err.message ? err.message : "Couldn't save settings.";
        toast({ message: msg });
        return null;
      }
    }

    function toggleSwitch(initialChecked, onToggle) {
      const stateLabel = h("span", { class: "t-caption" }, initialChecked ? "On" : "Off");
      return h("label", { class: "switch" },
        h("input", {
          type: "checkbox",
          checked: Boolean(initialChecked),
          onchange: (e) => {
            const checked = e.target.checked;
            stateLabel.textContent = checked ? "On" : "Off";
            onToggle(checked);
          },
        }),
        h("span", { class: "switch__track" }),
        stateLabel
      );
    }

    const currentPort = Number(settings.port ?? getPort());
    const portInput = h("input", {
      class: "input settings__port-input",
      type: "number",
      min: "1024",
      max: "65535",
      value: String(currentPort),
      "aria-label": "Daemon port",
    });
    const applyPortBtn = h("button", {
      class: "btn btn--sm btn--primary",
      type: "button",
      hidden: true,
      onClick: async () => {
        const nextPort = Number(portInput.value);
        if (!Number.isInteger(nextPort) || nextPort < 1024 || nextPort > 65535) {
          toast({ message: "Port must be between 1024 and 65535." });
          return;
        }
        applyPortBtn.disabled = true;
        applyPortBtn.textContent = "Restarting...";
        const res = await save({ port: nextPort }, "connection");
        if (res?.restartRequired) {
          setPort(nextPort);
          toast({ message: `Switching to port ${nextPort}...` });
          setTimeout(() => probeHealth(), 900);
        }
        applyPortBtn.disabled = false;
        applyPortBtn.textContent = "Apply & restart";
        applyPortBtn.hidden = true;
      },
    }, "Apply & restart");

    portInput.addEventListener("input", () => {
      const n = Number(portInput.value);
      applyPortBtn.hidden = !Number.isInteger(n) || n === currentPort;
    });

    card("connection", "Connection", () => [
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "App port"),
          h("span", { class: "t-caption" }, "Changing this restarts the Windows app on the new port.")
        ),
        h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
          portInput,
          applyPortBtn,
          h("button", { class: "btn btn--sm", type: "button", onClick: testConnection }, "Test connection"),
          h("button", { class: "btn btn--sm", type: "button", onClick: restartDaemon }, "Restart app")
        )
      )
    ]);

    card("expansion", "Expansion", (status) => [
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Terminator key"),
          h("span", { class: "t-caption" }, "Key you press right after typing a trigger.")
        ),
        h("div", { class: "segmented", role: "radiogroup", "aria-label": "Terminator" },
          ...["space", "enter", "tab"].map((v) =>
            h("label", null,
              h("input", {
                type: "radio",
                name: "terminator",
                value: v,
                checked: settings.terminator === v,
                onchange: () => { settings.terminator = v; save({ terminator: v }, "expansion", status); },
              }),
              h("span", null, v[0].toUpperCase() + v.slice(1))
            )
          )
        )
      ),
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Restore clipboard after paste"),
          h("span", { class: "t-caption" }, "Keeps your copied text, formatting, or images after expanding.")
        ),
        toggleSwitch(settings.restoreClipboard, (checked) => {
          settings.restoreClipboard = checked;
          save({ restoreClipboard: checked }, "expansion", status);
        })
      ),
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Paste method"),
          h("span", { class: "t-caption" }, "Clipboard paste keeps multi-line text and code symbols exact.")
        ),
        h("div", { class: "segmented", role: "radiogroup", "aria-label": "Paste method" },
          ...[
            { id: "clipboard", label: "Clipboard paste" },
            { id: "unicode", label: "Direct typing" },
          ].map((opt) =>
            h("label", null,
              h("input", {
                type: "radio",
                name: "injectionFallback",
                value: opt.id,
                checked: (settings.injectionFallback || "clipboard") === opt.id,
                onchange: () => { settings.injectionFallback = opt.id; save({ injectionFallback: opt.id }, "expansion", status); },
              }),
              h("span", null, opt.label)
            )
          )
        )
      ),
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Show suggestions while typing @"),
          h("span", { class: "t-caption" }, "Opens a lightweight list near your cursor as you type @.")
        ),
        toggleSwitch(settings.suggestPopup !== false, (checked) => {
          settings.suggestPopup = checked;
          save({ suggestPopup: checked }, "expansion", status);
        })
      ),
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Suggestion accept key"),
          h("span", { class: "t-caption" }, "Which key picks the highlighted suggestion.")
        ),
        h("div", { class: "segmented", role: "radiogroup", "aria-label": "Suggestion accept key" },
          ...[
            { id: "tab", label: "Tab" },
            { id: "enter", label: "Enter" },
            { id: "both", label: "Tab & Enter" },
          ].map((opt) =>
            h("label", null,
              h("input", {
                type: "radio",
                name: "suggestAcceptKey",
                value: opt.id,
                checked: (settings.suggestAcceptKey || "both") === opt.id,
                onchange: () => { settings.suggestAcceptKey = opt.id; save({ suggestAcceptKey: opt.id }, "expansion", status); },
              }),
              h("span", null, opt.label)
            )
          )
        )
      )
    ]);

    let isRecordingShortcut = false;
    let stopRecordShortcut = () => {};
    let isRecordingVoiceShortcut = false;
    let stopRecordVoiceShortcut = () => {};
    let isRecordingPasteFileShortcut = false;
    let stopRecordPasteFileShortcut = () => {};
    let stopRecordLiveChatShortcut = () => {};
    let stopRecordLiveChatScreenShortcut = () => {};

    card("translation", "Instant Translation", (status) => {
      const currentShortcut = settings.translateShortcut || "Ctrl+Alt+T";
      const shortcutBadge = h("span", { class: "code-token" }, formatShortcutLabel(currentShortcut));
      const shortcutHint = h("span", { class: "t-caption" }, "Select text in any text box and press this shortcut to translate.");
      const presetSelect = h("select", {
        class: "input",
        "aria-label": "Translation shortcut preset",
        style: { width: "auto" },
        onchange: async (e) => {
          const val = e.target.value;
          if (!val) return;
          const res = await save({ translateShortcut: val }, "translation", status);
          if (res?.translateShortcut) {
            settings.translateShortcut = res.translateShortcut;
            shortcutBadge.textContent = formatShortcutLabel(res.translateShortcut);
          }
        },
      },
        h("option", { value: "", selected: !TRANSLATE_SHORTCUT_PRESETS.some((p) => p.id === currentShortcut) }, "Custom shortcut"),
        ...TRANSLATE_SHORTCUT_PRESETS.map((p) =>
          h("option", { value: p.id, selected: p.id === currentShortcut }, p.label)
        )
      );

      const recordBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: () => {
          if (isRecordingShortcut) {
            stopRecordShortcut();
            return;
          }
          startRecordShortcut();
        },
      }, "Record shortcut");

      async function applyRecordedTranslateShortcut(value) {
        stopRecordShortcut();
        const res = await save({ translateShortcut: value }, "translation", status);
        if (res?.translateShortcut) {
          settings.translateShortcut = res.translateShortcut;
          shortcutBadge.textContent = formatShortcutLabel(res.translateShortcut);
          presetSelect.value = TRANSLATE_SHORTCUT_PRESETS.some((p) => p.id === res.translateShortcut)
            ? res.translateShortcut
            : "";
          shortcutHint.textContent = "Select text in any text box and press this shortcut to translate.";
        }
      }

      const onRecordKeydown = async (e) => {
        if (!isRecordingShortcut) return;
        e.preventDefault();
        e.stopPropagation();
        if (e.key === "Escape") {
          stopRecordShortcut();
          return;
        }
        if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return;
        const parsed = keyEventToShortcut(e);
        if (!parsed) {
          shortcutHint.textContent = "Use keys with Ctrl/Alt, F1–F24, or Mouse 3/4/5.";
          return;
        }
        if (parsed.error) {
          shortcutHint.textContent = parsed.error;
          return;
        }
        await applyRecordedTranslateShortcut(parsed.value);
      };

      const onRecordMousedown = async (e) => {
        if (!isRecordingShortcut) return;
        const parsed = mouseEventToShortcut(e);
        if (!parsed) return;
        e.preventDefault();
        e.stopPropagation();
        blockAuxMouseNav();
        await applyRecordedTranslateShortcut(parsed.value);
      };

      function startRecordShortcut() {
        stopRecordVoiceShortcut(true);
        stopRecordPasteFileShortcut(true);
        stopRecordLiveChatShortcut(true);
        stopRecordLiveChatScreenShortcut(true);
        isRecordingShortcut = true;
        recordBtn.textContent = "Press keys or Mouse 3/4/5...";
        shortcutHint.textContent = "Press keys, click Mouse 3/4/5, or trigger a mouse macro (map button 6+ to F13–F24). Esc cancels.";
        request("/api/translate/recording", { method: "POST", body: { active: true } }).catch(() => {});
        window.addEventListener("keydown", onRecordKeydown, true);
        window.addEventListener("mousedown", onRecordMousedown, true);
      }

      stopRecordShortcut = (keepDaemonRecording = false) => {
        if (!isRecordingShortcut) return;
        isRecordingShortcut = false;
        recordBtn.textContent = "Record shortcut";
        window.removeEventListener("keydown", onRecordKeydown, true);
        window.removeEventListener("mousedown", onRecordMousedown, true);
        if (!keepDaemonRecording) {
          request("/api/translate/recording", { method: "POST", body: { active: false } }).catch(() => {});
        }
      };

      const targetSelect = h("select", {
        class: "input",
        "aria-label": "Target language",
        style: { width: "auto" },
        onchange: (e) => {
          settings.translateTargetLang = e.target.value;
          save({ translateTargetLang: e.target.value }, "translation", status);
        },
      },
        ...TARGET_LANGS.map((lang) =>
          h("option", { value: lang.id, selected: (settings.translateTargetLang || "en") === lang.id }, lang.label)
        )
      );

      const testInput = h("input", {
        class: "input",
        type: "text",
        placeholder: "Type any non-English text to test (e.g. Bonjour tout le monde)",
        "aria-label": "Sample text to translate",
        style: { flex: "1", minWidth: "220px" },
      });
      const testOutput = h("span", { class: "t-caption", role: "status" }, "");
      const testBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: async () => {
          const sample = testInput.value.trim() || "Bonjour tout le monde";
          if (!testInput.value.trim()) testInput.value = sample;
          testBtn.disabled = true;
          testBtn.textContent = "Translating...";
          testOutput.textContent = "";
          try {
            const res = await request("/api/translate/test", {
              method: "POST",
              timeout: 10000,
              body: { text: sample, to: settings.translateTargetLang || "en" },
            });
            if (res?.translatedText) {
              const from = (res.from || "auto").toUpperCase();
              const to = (res.to || "en").toUpperCase();
              const tag = res.cached ? "cached" : `${res.latencyMs ?? 0}ms`;
              testOutput.textContent = `${from} → ${to}: ${res.translatedText} (${tag})`;
            }
          } catch (err) {
            testOutput.textContent = err instanceof ApiError && err.status === 404
              ? "Windows app needs an update (v0.1.2+) to support translation."
              : (err instanceof ApiError && err.message ? err.message : "Translation test failed.");
          } finally {
            testBtn.disabled = false;
            testBtn.textContent = "Test translate";
          }
        },
      }, "Test translate");

      return [
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Translate selected text with shortcut"),
            h("span", { class: "t-caption" }, "Auto-detects any language and translates directly in any Windows app. Only text you explicitly trigger is sent over HTTPS.")
          ),
          toggleSwitch(settings.translateEnabled !== false, (checked) => {
            settings.translateEnabled = checked;
            save({ translateEnabled: checked }, "translation", status);
          })
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Shortcut"),
            shortcutHint
          ),
          h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
            shortcutBadge,
            presetSelect,
            recordBtn
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Target language"),
            h("span", { class: "t-caption" }, "Source language is always auto-detected.")
          ),
          targetSelect
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "When triggered"),
            h("span", { class: "t-caption" }, "Smart replaces editable text boxes immediately and shows a copy popup on read-only pages.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Translation mode" },
            ...[
              { id: "smart", label: "Smart" },
              { id: "replace", label: "Replace" },
              { id: "popup", label: "Popup" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "translateMode",
                  value: opt.id,
                  checked: (settings.translateMode || "smart") === opt.id,
                  onchange: () => {
                    settings.translateMode = opt.id;
                    save({ translateMode: opt.id }, "translation", status);
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Show floating status indicator"),
            h("span", { class: "t-caption" }, "Displays a subtle pill near your cursor while translating or if an error occurs.")
          ),
          toggleSwitch(settings.translateShowFeedback !== false, (checked) => {
            settings.translateShowFeedback = checked;
            save({ translateShowFeedback: checked }, "translation", status);
          })
        ),
        h("div", { class: "settings__row settings__row--stack" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Test translation"),
            testOutput
          ),
          h("div", { class: "settings__field-row" },
            testInput,
            testBtn
          )
        )
      ];
    });

    card("voice", "Voice Dictation (Gemini Live)", (status) => {
      const currentShortcut = settings.voiceShortcut || "Ctrl+Alt+V";
      const shortcutBadge = h("span", { class: "code-token" }, formatShortcutLabel(currentShortcut));
      const shortcutHint = h(
        "span",
        { class: "t-caption" },
        "Tap for hands-free toggle, or hold while speaking and release to paste."
      );

      const presetSelect = h("select", {
        class: "input",
        "aria-label": "Voice dictation shortcut preset",
        style: { width: "auto" },
        onchange: async (e) => {
          const val = e.target.value;
          if (!val) return;
          const res = await save({ voiceShortcut: val }, "voice", status);
          if (res?.voiceShortcut) {
            settings.voiceShortcut = res.voiceShortcut;
            shortcutBadge.textContent = formatShortcutLabel(res.voiceShortcut);
          }
        },
      },
        h("option", { value: "", selected: !VOICE_SHORTCUT_PRESETS.some((p) => p.id === currentShortcut) }, "Custom shortcut"),
        ...VOICE_SHORTCUT_PRESETS.map((p) =>
          h("option", { value: p.id, selected: p.id === currentShortcut }, p.label)
        )
      );

      const recordBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: () => {
          if (isRecordingVoiceShortcut) {
            stopRecordVoiceShortcut();
            return;
          }
          stopRecordShortcut(true);
          stopRecordPasteFileShortcut(true);
          stopRecordLiveChatShortcut(true);
          stopRecordLiveChatScreenShortcut(true);
          startRecordVoiceShortcut();
        },
      }, "Record shortcut");

      async function applyRecordedVoiceShortcut(value) {
        stopRecordVoiceShortcut();
        const res = await save({ voiceShortcut: value }, "voice", status);
        if (res?.voiceShortcut) {
          settings.voiceShortcut = res.voiceShortcut;
          shortcutBadge.textContent = formatShortcutLabel(res.voiceShortcut);
          presetSelect.value = VOICE_SHORTCUT_PRESETS.some((p) => p.id === res.voiceShortcut)
            ? res.voiceShortcut
            : "";
          shortcutHint.textContent = "Tap for hands-free toggle, or hold while speaking and release to paste.";
        }
      }

      const onRecordVoiceKeydown = async (e) => {
        if (!isRecordingVoiceShortcut) return;
        e.preventDefault();
        e.stopPropagation();
        if (e.key === "Escape") {
          stopRecordVoiceShortcut();
          return;
        }
        if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return;
        const parsed = keyEventToShortcut(e);
        if (!parsed) {
          shortcutHint.textContent = "Use keys with Ctrl/Alt, F1–F24, or Mouse 3/4/5.";
          return;
        }
        if (parsed.error) {
          shortcutHint.textContent = parsed.error;
          return;
        }
        await applyRecordedVoiceShortcut(parsed.value);
      };

      const onRecordVoiceMousedown = async (e) => {
        if (!isRecordingVoiceShortcut) return;
        const parsed = mouseEventToShortcut(e);
        if (!parsed) return;
        e.preventDefault();
        e.stopPropagation();
        blockAuxMouseNav();
        await applyRecordedVoiceShortcut(parsed.value);
      };

      function startRecordVoiceShortcut() {
        isRecordingVoiceShortcut = true;
        recordBtn.textContent = "Press keys or Mouse 3/4/5...";
        shortcutHint.textContent = "Press keys, click Mouse 3/4/5, or trigger a mouse macro (map button 6+ to F13–F24). Esc cancels.";
        request("/api/translate/recording", { method: "POST", body: { active: true } }).catch(() => {});
        window.addEventListener("keydown", onRecordVoiceKeydown, true);
        window.addEventListener("mousedown", onRecordVoiceMousedown, true);
      }

      stopRecordVoiceShortcut = (keepDaemonRecording = false) => {
        if (!isRecordingVoiceShortcut) return;
        isRecordingVoiceShortcut = false;
        recordBtn.textContent = "Record shortcut";
        window.removeEventListener("keydown", onRecordVoiceKeydown, true);
        window.removeEventListener("mousedown", onRecordVoiceMousedown, true);
        if (!keepDaemonRecording) {
          request("/api/translate/recording", { method: "POST", body: { active: false } }).catch(() => {});
        }
      };

      const keyStatus = h(
        "span",
        { class: "t-caption", role: "status" },
        settings.voiceApiKeySet ? "Encrypted key saved on this PC." : "No Gemini API key saved yet."
      );
      const keyInput = h("input", {
        class: "input",
        type: "password",
        autocomplete: "off",
        spellcheck: "false",
        placeholder: settings.voiceApiKeySet ? "Enter new key to replace..." : "Paste Gemini API key (AIza...)",
        "aria-label": "Gemini API key",
        style: { flex: "1", minWidth: "220px" },
      });
      const saveKeyBtn = h("button", {
        class: "btn btn--sm btn--primary",
        type: "button",
        onClick: async () => {
          const val = keyInput.value.trim();
          if (!val) {
            toast({ message: "Paste your Gemini API key first." });
            return;
          }
          saveKeyBtn.disabled = true;
          try {
            const res = await request("/api/voice/key", { method: "POST", body: { apiKey: val } });
            keyInput.value = "";
            settings.voiceApiKeySet = Boolean(res?.voiceApiKeySet);
            keyInput.placeholder = settings.voiceApiKeySet ? "Enter new key to replace..." : "Paste Gemini API key (AIza...)";
            keyStatus.textContent = settings.voiceApiKeySet ? "Encrypted key saved on this PC." : "No Gemini API key saved yet.";
            clearKeyBtn.hidden = !settings.voiceApiKeySet;
            toast({ message: "Gemini API key saved securely." });
          } catch (err) {
            toast({ message: err instanceof ApiError && err.message ? err.message : "Couldn't save API key." });
          } finally {
            saveKeyBtn.disabled = false;
          }
        },
      }, "Save key");
      const clearKeyBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        hidden: !settings.voiceApiKeySet,
        onClick: async () => {
          clearKeyBtn.disabled = true;
          try {
            await request("/api/voice/key", { method: "POST", body: { apiKey: "" } });
            settings.voiceApiKeySet = false;
            keyInput.placeholder = "Paste Gemini API key (AIza...)";
            keyStatus.textContent = "Key removed.";
            clearKeyBtn.hidden = true;
            toast({ message: "Gemini API key cleared." });
          } catch {
            toast({ message: "Couldn't clear API key." });
          } finally {
            clearKeyBtn.disabled = false;
          }
        },
      }, "Clear");
      const testVoiceBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: async () => {
          testVoiceBtn.disabled = true;
          testVoiceBtn.textContent = "Testing...";
          try {
            const res = await request("/api/voice/test", { method: "POST", timeout: 10000 });
            keyStatus.textContent = `Connected to ${res.model} (${res.latencyMs ?? 0}ms).`;
          } catch (err) {
            keyStatus.textContent = err instanceof ApiError && err.message
              ? err.message
              : "Gemini Live connection test failed.";
          } finally {
            testVoiceBtn.disabled = false;
            testVoiceBtn.textContent = "Test connection";
          }
        },
      }, "Test connection");

      const targetSelect = h("select", {
        class: "input",
        "aria-label": "Voice target language",
        style: { width: "auto" },
        onchange: (e) => {
          settings.voiceTargetLang = e.target.value;
          save({ voiceTargetLang: e.target.value }, "voice", status);
        },
      },
        ...TARGET_LANGS.map((lang) =>
          h("option", { value: lang.id, selected: (settings.voiceTargetLang || "en") === lang.id }, lang.label)
        )
      );

      const curDevId = settings.voiceDeviceId || "";
      const micSelect = h("select", {
        class: "input",
        "aria-label": "Microphone input device",
        style: { width: "auto", maxWidth: "280px" },
        onchange: async (e) => {
          const val = e.target.value;
          settings.voiceDeviceId = val;
          await save({ voiceDeviceId: val }, "voice", status);
        },
      }, h("option", { value: "", selected: !curDevId }, "System default microphone"));

      const micChipHost = h("span");
      const micDetail = h(
        "span",
        { class: "t-caption", role: "status" },
        "Speak for 2.5s to verify level, background noise, clipping, and Bluetooth HFP (100% local, zero API usage)."
      );

      function renderMicVerdict(res) {
        if (!res || !res.grade) return;
        const tone = res.grade === "good" ? "success" : res.grade === "okay" ? "warning" : "danger";
        const icon = res.grade === "good" ? "status-ok" : "status-warn";
        const text = res.reason ? `${res.label} · ${res.reason}` : res.label;
        micChipHost.replaceChildren(
          h("span", { class: `chip chip--${tone}` }, useIcon(icon, "sm"), text)
        );
        const parts = [];
        if (res.deviceName) parts.push(res.deviceName);
        if (res.speechDetected && Number.isFinite(res.snrDb)) parts.push(`SNR ${res.snrDb} dB`);
        if (Number.isFinite(res.noiseDbfs)) parts.push(`Noise ${res.noiseDbfs} dBFS`);
        if (res.clippingPct > 0.1) parts.push(`Clip ${res.clippingPct}%`);
        if (res.dropouts > 0) parts.push(`${res.dropouts} drops`);
        micDetail.textContent = `${parts.join(" · ")}${parts.length ? " — " : ""}${res.hint || ""}`;
      }

      if (state.health?.micQuality?.deviceName) {
        renderMicVerdict(state.health.micQuality);
      }

      const testMicBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: async () => {
          testMicBtn.disabled = true;
          testMicBtn.textContent = "Listening (2.5s)...";
          micDetail.textContent = "Speak naturally into your microphone...";
          try {
            const res = await request("/api/voice/mic-check", {
              method: "POST",
              timeout: 8000,
              body: { deviceId: micSelect.value || "" },
            });
            renderMicVerdict(res);
          } catch (err) {
            micChipHost.replaceChildren();
            micDetail.textContent = err instanceof ApiError && err.message
              ? err.message
              : "Couldn't test microphone quality.";
          } finally {
            testMicBtn.disabled = false;
            testMicBtn.textContent = "Test mic quality";
          }
        },
      }, "Test mic quality");

      request("/api/voice/devices", { timeout: 3000 }).then((res) => {
        if (!micSelect.isConnected || !Array.isArray(res?.devices)) return;
        const selected = settings.voiceDeviceId || "";
        const opts = [h("option", { value: "", selected: !selected }, "System default microphone")];
        for (const d of res.devices) {
          const flags = [];
          if (d.isBtHfp) flags.push("BT HFP");
          if (d.muted) flags.push("Muted");
          const suffix = flags.length ? ` (${flags.join(", ")})` : "";
          opts.push(h("option", { value: d.id, selected: d.id === selected }, `${d.name}${suffix}`));
        }
        micSelect.replaceChildren(...opts);
      }).catch(() => {});

      return [
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Speak Roman Urdu + English to type"),
            h("span", { class: "t-caption" }, "Streams mic audio to Gemini 4 Live on hotkey only. Mic stays closed when idle.")
          ),
          toggleSwitch(settings.voiceEnabled !== false, (checked) => {
            settings.voiceEnabled = checked;
            save({ voiceEnabled: checked }, "voice", status);
          })
        ),
        h("div", { class: "settings__row settings__row--stack" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Gemini API key"),
            keyStatus
          ),
          h("div", { class: "settings__field-row" },
            keyInput,
            saveKeyBtn,
            clearKeyBtn,
            testVoiceBtn
          )
        ),
        h("div", { class: "settings__row settings__row--stack" },
          h("div", { class: "settings__row-text" },
            h("div", { style: { display: "flex", alignItems: "center", gap: "var(--space-2)", flexWrap: "wrap" } },
              h("span", { class: "t-body" }, "Microphone & quality"),
              micChipHost
            ),
            micDetail
          ),
          h("div", { class: "settings__field-row" },
            micSelect,
            testMicBtn
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Shortcut"),
            shortcutHint
          ),
          h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
            shortcutBadge,
            presetSelect,
            recordBtn
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Trigger behavior"),
            h("span", { class: "t-caption" }, "Smart lets you quick-tap to toggle or hold down while speaking.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Voice trigger mode" },
            ...[
              { id: "smart", label: "Smart" },
              { id: "hold", label: "Hold" },
              { id: "toggle", label: "Toggle" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "voiceTriggerMode",
                  value: opt.id,
                  checked: (settings.voiceTriggerMode || "smart") === opt.id,
                  onchange: () => {
                    settings.voiceTriggerMode = opt.id;
                    save({ voiceTriggerMode: opt.id }, "voice", status);
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Output format"),
            h("span", { class: "t-caption" }, "Choose translated text, Roman Urdu transcript, or both.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Voice output format" },
            ...[
              { id: "english", label: "Translated" },
              { id: "roman_urdu", label: "Roman Urdu" },
              { id: "both", label: "Both" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "voiceOutputFormat",
                  value: opt.id,
                  checked: (settings.voiceOutputFormat || "english") === opt.id,
                  onchange: () => {
                    settings.voiceOutputFormat = opt.id;
                    save({ voiceOutputFormat: opt.id }, "voice", status);
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Target language"),
            h("span", { class: "t-caption" }, "Language for the translated dictation output.")
          ),
          targetSelect
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "When finished"),
            h("span", { class: "t-caption" }, "Smart pastes into editable fields and opens a popup on read-only screens.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Voice output mode" },
            ...[
              { id: "smart", label: "Smart" },
              { id: "replace", label: "Insert" },
              { id: "popup", label: "Popup" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "voiceMode",
                  value: opt.id,
                  checked: (settings.voiceMode || "smart") === opt.id,
                  onchange: () => {
                    settings.voiceMode = opt.id;
                    save({ voiceMode: opt.id }, "voice", status);
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Show floating status indicator"),
            h("span", { class: "t-caption" }, "Shows Listening and Translating pills near your cursor.")
          ),
          toggleSwitch(settings.voiceShowFeedback !== false, (checked) => {
            settings.voiceShowFeedback = checked;
            save({ voiceShowFeedback: checked }, "voice", status);
          })
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Pause background media while speaking"),
            h("span", { class: "t-caption" }, "Pauses playing music or videos on voice start and resumes once translated text appears.")
          ),
          toggleSwitch(settings.voicePauseMedia !== false, (checked) => {
            settings.voicePauseMedia = checked;
            save({ voicePauseMedia: checked }, "voice", status);
          })
        ),
        (() => {
          const curModel = settings.voiceModel || VOICE_ADVANCED_DEFAULTS.voiceModel;
          const isPresetModel = VOICE_MODEL_PRESETS.some((m) => m.id === curModel);
          const modelInput = h("input", {
            class: "input t-mono",
            type: "text",
            value: curModel,
            placeholder: "gemini-4-live",
            "aria-label": "Custom Gemini model ID",
            style: { width: "210px" },
            hidden: isPresetModel,
            onchange: async () => {
              const val = modelInput.value.trim();
              if (!val) return;
              const res = await save({ voiceModel: val }, "voice", status);
              if (res?.voiceModel) {
                settings.voiceModel = res.voiceModel;
                modelInput.value = res.voiceModel;
              }
            },
          });
          const modelSelect = h("select", {
            class: "input",
            "aria-label": "Gemini Live model",
            style: { width: "auto" },
            onchange: async (e) => {
              const val = e.target.value;
              if (!val) {
                modelInput.hidden = false;
                modelInput.focus();
                return;
              }
              modelInput.hidden = true;
              modelInput.value = val;
              settings.voiceModel = val;
              await save({ voiceModel: val }, "voice", status);
            },
          },
            ...VOICE_MODEL_PRESETS.map((m) =>
              h("option", { value: m.id, selected: m.id === curModel }, m.label)
            ),
            h("option", { value: "", selected: !isPresetModel }, "Custom model ID")
          );

          const curTemp = Number.isFinite(Number(settings.voiceTemperature))
            ? Number(settings.voiceTemperature)
            : VOICE_ADVANCED_DEFAULTS.voiceTemperature;
          const tempValueLabel = h("span", { class: "code-token", style: { minWidth: "36px", textAlign: "right" } }, curTemp.toFixed(2));
          const tempRange = h("input", {
            type: "range",
            min: "0",
            max: "1",
            step: "0.05",
            value: String(curTemp),
            "aria-label": "Model temperature",
            style: { width: "140px" },
            onInput: () => {
              tempValueLabel.textContent = Number(tempRange.value).toFixed(2);
            },
            onchange: async () => {
              const val = Number(tempRange.value);
              settings.voiceTemperature = val;
              await save({ voiceTemperature: val }, "voice", status);
            },
          });

          const promptCount = h("span", { class: "t-caption t-mono" }, `${(settings.voiceCustomPrompt || "").length} / 2000`);
          const promptArea = h("textarea", {
            class: "textarea",
            rows: "4",
            maxlength: "2000",
            placeholder: "Add domain vocabulary, brand names, or style rules (e.g. ZeroCommit, Turso, Cloudflare)...",
            "aria-label": "Custom voice instructions",
            style: { minHeight: "104px" },
            onInput: () => {
              promptCount.textContent = `${promptArea.value.length} / 2000`;
            },
            onBlur: async () => {
              const next = promptArea.value.trim();
              if (next === (settings.voiceCustomPrompt || "")) return;
              const res = await save({ voiceCustomPrompt: next }, "voice", status);
              if (res && typeof res.voiceCustomPrompt === "string") {
                settings.voiceCustomPrompt = res.voiceCustomPrompt;
                promptArea.value = res.voiceCustomPrompt;
                promptCount.textContent = `${res.voiceCustomPrompt.length} / 2000`;
              }
            },
          });
          promptArea.value = settings.voiceCustomPrompt || "";

          const savePromptBtn = h("button", {
            class: "btn btn--sm",
            type: "button",
            onClick: async () => {
              const next = promptArea.value.trim();
              const res = await save({ voiceCustomPrompt: next }, "voice", status);
              if (res && typeof res.voiceCustomPrompt === "string") {
                settings.voiceCustomPrompt = res.voiceCustomPrompt;
                promptArea.value = res.voiceCustomPrompt;
                promptCount.textContent = `${res.voiceCustomPrompt.length} / 2000`;
              }
            },
          }, "Save instructions");

          const overrideCheckbox = h("input", {
            type: "checkbox",
            checked: Boolean(settings.voiceOverridePrompt),
            onchange: (e) => {
              const checked = e.target.checked;
              overrideStateLabel.textContent = checked ? "On" : "Off";
              settings.voiceOverridePrompt = checked;
              save({ voiceOverridePrompt: checked }, "voice", status);
            },
          });
          const overrideStateLabel = h("span", { class: "t-caption" }, settings.voiceOverridePrompt ? "On" : "Off");

          const rmsInput = h("input", {
            class: "input settings__port-input",
            type: "number",
            min: "20",
            max: "1500",
            step: "10",
            value: String(settings.voiceSilenceRms ?? VOICE_ADVANCED_DEFAULTS.voiceSilenceRms),
            "aria-label": "Silence RMS threshold",
            onchange: async () => {
              const val = Math.min(1500, Math.max(20, Math.round(Number(rmsInput.value) || 140)));
              rmsInput.value = String(val);
              settings.voiceSilenceRms = val;
              await save({ voiceSilenceRms: val }, "voice", status);
            },
          });

          const tailPadInput = h("input", {
            class: "input settings__port-input",
            type: "number",
            min: "0",
            max: "600",
            step: "20",
            value: String(settings.voiceTailPadMs ?? VOICE_ADVANCED_DEFAULTS.voiceTailPadMs),
            "aria-label": "End tail-pad milliseconds",
            onchange: async () => {
              const val = Math.min(600, Math.max(0, Math.round(Number(tailPadInput.value) || 0)));
              tailPadInput.value = String(val);
              settings.voiceTailPadMs = val;
              await save({ voiceTailPadMs: val }, "voice", status);
            },
          });

          const thinkingInputs = [];
          const thinkingRadios = h("div", { class: "segmented", role: "radiogroup", "aria-label": "Thinking level" },
            ...[
              { id: "minimal", label: "Minimal" },
              { id: "low", label: "Low" },
              { id: "medium", label: "Medium" },
              { id: "high", label: "High" },
            ].map((opt) => {
              const radio = h("input", {
                type: "radio",
                name: "voiceThinkingLevel",
                value: opt.id,
                checked: (settings.voiceThinkingLevel || "minimal") === opt.id,
                onchange: () => {
                  settings.voiceThinkingLevel = opt.id;
                  save({ voiceThinkingLevel: opt.id }, "voice", status);
                },
              });
              thinkingInputs.push(radio);
              return h("label", null, radio, h("span", null, opt.label));
            })
          );

          const resetBtn = h("button", {
            class: "btn btn--sm",
            type: "button",
            onClick: async () => {
              const res = await save(VOICE_ADVANCED_DEFAULTS, "voice", status);
              if (!res) return;
              Object.assign(settings, VOICE_ADVANCED_DEFAULTS);
              modelSelect.value = VOICE_ADVANCED_DEFAULTS.voiceModel;
              modelInput.value = VOICE_ADVANCED_DEFAULTS.voiceModel;
              modelInput.hidden = true;
              for (const r of thinkingInputs) r.checked = r.value === VOICE_ADVANCED_DEFAULTS.voiceThinkingLevel;
              tempRange.value = String(VOICE_ADVANCED_DEFAULTS.voiceTemperature);
              tempValueLabel.textContent = VOICE_ADVANCED_DEFAULTS.voiceTemperature.toFixed(2);
              promptArea.value = "";
              promptCount.textContent = "0 / 2000";
              overrideCheckbox.checked = false;
              overrideStateLabel.textContent = "Off";
              rmsInput.value = String(VOICE_ADVANCED_DEFAULTS.voiceSilenceRms);
              tailPadInput.value = String(VOICE_ADVANCED_DEFAULTS.voiceTailPadMs);
              toast({ message: "Voice parameters reset to defaults." });
            },
          }, "Reset parameters to defaults");

          return h("details", { class: "settings__details" },
            h("summary", { class: "t-label settings__summary" }, "Advanced prompt & model parameters"),
            h("div", { style: { display: "flex", flexDirection: "column", gap: "var(--space-4)", marginTop: "var(--space-4)" } },
              h("div", { class: "settings__row" },
                h("div", { class: "settings__row-text" },
                  h("span", { class: "t-body" }, "Live model"),
                  h("span", { class: "t-caption" }, "Switch Gemini Live model ID without rebuilding the app.")
                ),
                h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
                  modelSelect,
                  modelInput
                )
              ),
              h("div", { class: "settings__row" },
                h("div", { class: "settings__row-text" },
                  h("span", { class: "t-body" }, "Thinking level"),
                  h("span", { class: "t-caption" }, "Minimal is fastest and lowest TPM. Low sharpens complex mixed-language sentences.")
                ),
                thinkingRadios
              ),
              h("div", { class: "settings__row" },
                h("div", { class: "settings__row-text" },
                  h("span", { class: "t-body" }, "Temperature"),
                  h("span", { class: "t-caption" }, "Lower values (0.00–0.20) give stricter, hallucination-free dictation.")
                ),
                h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center" } },
                  tempRange,
                  tempValueLabel
                )
              ),
              h("div", { style: { display: "flex", flexDirection: "column", gap: "var(--space-2)" } },
                h("div", { class: "settings__row" },
                  h("div", { class: "settings__row-text" },
                    h("span", { class: "t-body" }, "Custom instructions & vocabulary"),
                    h("span", { class: "t-caption" }, "Appended to the built-in translator rules so the deliver tool contract stays intact.")
                  ),
                  h("div", { class: "editor__group-tags" },
                    ...VOICE_PROMPT_PRESETS.map((p) =>
                      h("button", {
                        type: "button",
                        class: "tag-btn",
                        onClick: async () => {
                          promptArea.value = p.text;
                          promptCount.textContent = `${p.text.length} / 2000`;
                          settings.voiceCustomPrompt = p.text;
                          await save({ voiceCustomPrompt: p.text }, "voice", status);
                        },
                      }, p.label)
                    )
                  )
                ),
                promptArea,
                h("div", { style: { display: "flex", justifyContent: "space-between", alignItems: "center", gap: "var(--space-2)" } },
                  promptCount,
                  savePromptBtn
                )
              ),
              h("div", { class: "settings__row" },
                h("div", { class: "settings__row-text" },
                  h("span", { class: "t-body" }, "Replace built-in instructions"),
                  h("span", { class: "t-caption" }, "Expert mode: send only your custom instructions as the full system prompt.")
                ),
                h("label", { class: "switch" },
                  overrideCheckbox,
                  h("span", { class: "switch__track" }),
                  overrideStateLabel
                )
              ),
              h("div", { class: "settings__row" },
                h("div", { class: "settings__row-text" },
                  h("span", { class: "t-body" }, "Silence threshold (RMS) & end tail-pad (ms)"),
                  h("span", { class: "t-caption" }, "Raise RMS in noisy rooms; keep tail-pad 150–250ms so the last word is never clipped.")
                ),
                h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
                  h("span", { class: "t-caption" }, "RMS"),
                  rmsInput,
                  h("span", { class: "t-caption" }, "Tail ms"),
                  tailPadInput
                )
              ),
              h("div", { style: { display: "flex", justifyContent: "flex-end" } }, resetBtn)
            )
          );
        })(),
      ];
    });

    card("live-chat", "Live Talk & Screen (Gemini Live)", (status) => {
      function buildShortcutRow({
        field,
        label,
        defaultShortcut,
        defaultHint,
        presets,
        ariaLabel,
        registerStop,
        stopPeer,
      }) {
        const current = settings[field] || defaultShortcut;
        const badge = h("span", { class: "code-token" }, formatShortcutLabel(current));
        const hint = h("span", { class: "t-caption" }, defaultHint);
        const select = h("select", {
          class: "input",
          "aria-label": ariaLabel,
          style: { width: "auto" },
          onchange: async (e) => {
            const val = e.target.value;
            if (!val) return;
            const res = await save({ [field]: val }, "live-chat", status);
            if (res?.[field]) {
              settings[field] = res[field];
              badge.textContent = formatShortcutLabel(res[field]);
            }
          },
        },
          h("option", { value: "", selected: !presets.some((p) => p.id === current) }, "Custom shortcut"),
          ...presets.map((p) => h("option", { value: p.id, selected: p.id === current }, p.label))
        );

        let recording = false;
        const recordBtn = h("button", {
          class: "btn btn--sm",
          type: "button",
          onClick: () => {
            if (recording) {
              stop();
              return;
            }
            stopRecordShortcut(true);
            stopRecordVoiceShortcut(true);
            stopRecordPasteFileShortcut(true);
            stopPeer(true);
            start();
          },
        }, "Record shortcut");

        async function applyRecorded(value) {
          stop();
          const res = await save({ [field]: value }, "live-chat", status);
          if (res?.[field]) {
            settings[field] = res[field];
            badge.textContent = formatShortcutLabel(res[field]);
            select.value = presets.some((p) => p.id === res[field]) ? res[field] : "";
            hint.textContent = defaultHint;
          }
        }

        const onKeydown = async (e) => {
          if (!recording || e.repeat) return;
          e.preventDefault();
          e.stopPropagation();
          if (e.key === "Escape") {
            stop();
            return;
          }
          if (isModifierKeyEvent(e)) return;
          const parsed = keyEventToShortcut(e);
          if (!parsed) {
            hint.textContent = "Use keys with Ctrl/Alt, F1–F24, or Mouse 3/4/5.";
            return;
          }
          if (parsed.error) {
            hint.textContent = parsed.error;
            return;
          }
          await applyRecorded(parsed.value);
        };

        const onMousedown = async (e) => {
          if (!recording) return;
          const parsed = mouseEventToShortcut(e);
          if (!parsed) return;
          e.preventDefault();
          e.stopPropagation();
          blockAuxMouseNav();
          await applyRecorded(parsed.value);
        };

        const onBlur = () => stop();

        function start() {
          recording = true;
          recordBtn.blur();
          recordBtn.textContent = "Press keys or Mouse 3/4/5...";
          hint.textContent = "Press keys, click Mouse 3/4/5, or trigger a mouse macro. Esc cancels.";
          request("/api/translate/recording", { method: "POST", body: { active: true } }).catch(() => {});
          window.addEventListener("keydown", onKeydown, true);
          window.addEventListener("mousedown", onMousedown, true);
          window.addEventListener("blur", onBlur);
        }

        function stop(keepDaemonRecording = false) {
          if (!recording) return;
          recording = false;
          recordBtn.textContent = "Record shortcut";
          hint.textContent = defaultHint;
          window.removeEventListener("keydown", onKeydown, true);
          window.removeEventListener("mousedown", onMousedown, true);
          window.removeEventListener("blur", onBlur);
          if (!keepDaemonRecording) {
            request("/api/translate/recording", { method: "POST", body: { active: false } }).catch(() => {});
          }
        }

        registerStop(stop);

        return h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, label),
            hint
          ),
          h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
            badge,
            select,
            recordBtn
          )
        );
      }

      const curVoice = settings.liveChatVoice || "Puck";
      const isPresetVoice = LIVE_CHAT_VOICES.some((v) => v.id === curVoice);
      const voiceStatus = h(
        "span",
        { class: "t-caption", role: "status" },
        "Applies on your next Live Talk call. Falls back to Puck if a custom voice is rejected."
      );
      const customVoiceInput = h("input", {
        class: "input t-mono",
        type: "text",
        value: curVoice,
        placeholder: "e.g. Puck or voice_...",
        "aria-label": "Custom Gemini Live voice ID",
        style: { width: "170px" },
        hidden: isPresetVoice,
        onchange: async () => {
          const val = customVoiceInput.value.trim();
          if (!val) return;
          const res = await save({ liveChatVoice: val }, "live-chat", status);
          if (res?.liveChatVoice) {
            settings.liveChatVoice = res.liveChatVoice;
            customVoiceInput.value = res.liveChatVoice;
          }
        },
      });
      const voiceSelect = h("select", {
        class: "input",
        "aria-label": "Gemini Live voice",
        style: { width: "auto" },
        onchange: async (e) => {
          const val = e.target.value;
          if (!val) {
            customVoiceInput.hidden = false;
            customVoiceInput.focus();
            return;
          }
          customVoiceInput.hidden = true;
          customVoiceInput.value = val;
          settings.liveChatVoice = val;
          await save({ liveChatVoice: val }, "live-chat", status);
        },
      },
        ...LIVE_CHAT_VOICES.map((v) =>
          h("option", { value: v.id, selected: v.id === curVoice }, v.label)
        ),
        h("option", { value: "", selected: !isPresetVoice }, "Custom voice ID")
      );
      const previewVoiceBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: async () => {
          const selected = voiceSelect.value || customVoiceInput.value.trim() || settings.liveChatVoice || "Puck";
          previewVoiceBtn.disabled = true;
          previewVoiceBtn.textContent = "Playing...";
          try {
            const res = await request("/api/live/voice-preview", {
              method: "POST",
              timeout: 12000,
              body: { voice: selected },
            });
            voiceStatus.textContent = res?.cached
              ? `Playing ${res.voice} (cached).`
              : `Playing ${res?.voice || selected}.`;
          } catch (err) {
            voiceStatus.textContent = err instanceof ApiError && err.message
              ? err.message
              : "Couldn't preview voice.";
          } finally {
            previewVoiceBtn.disabled = false;
            previewVoiceBtn.textContent = "Preview voice";
          }
        },
      }, "Preview voice");

      const maxSecInput = h("input", {
        class: "input settings__port-input",
        type: "number",
        min: "15",
        max: "300",
        step: "15",
        value: String(settings.liveChatScreenMaxSec ?? 90),
        "aria-label": "Screen-share timeout in seconds",
        onchange: async () => {
          const val = Math.min(300, Math.max(15, Math.round(Number(maxSecInput.value) || 90)));
          maxSecInput.value = String(val);
          settings.liveChatScreenMaxSec = val;
          await save({ liveChatScreenMaxSec: val }, "live-chat", status);
        },
      });

      return [
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Talk directly to Gemini Live"),
            h("span", { class: "t-caption" }, "Reuses your saved Gemini API key and Live model. Read-only sandbox with instant start and kill.")
          ),
          toggleSwitch(settings.liveChatEnabled !== false, (checked) => {
            settings.liveChatEnabled = checked;
            save({ liveChatEnabled: checked }, "live-chat", status);
          })
        ),
        buildShortcutRow({
          field: "liveChatShortcut",
          label: "Talk shortcut",
          defaultShortcut: "Alt+B",
          defaultHint: "Press once to start talking immediately; press again or Esc to stop instantly.",
          presets: LIVE_CHAT_SHORTCUT_PRESETS,
          ariaLabel: "Live Talk shortcut preset",
          registerStop: (fn) => { stopRecordLiveChatShortcut = fn; },
          stopPeer: (keep) => stopRecordLiveChatScreenShortcut(keep),
        }),
        buildShortcutRow({
          field: "liveChatScreenShortcut",
          label: "Screen-share shortcut",
          defaultShortcut: "Alt+Shift+S",
          defaultHint: "Toggles active-monitor sharing during a call (or starts Talk + Screen together when idle).",
          presets: LIVE_CHAT_SCREEN_SHORTCUT_PRESETS,
          ariaLabel: "Live Screen-share shortcut preset",
          registerStop: (fn) => { stopRecordLiveChatScreenShortcut = fn; },
          stopPeer: (keep) => stopRecordLiveChatShortcut(keep),
        }),
        h("div", { class: "settings__row settings__row--stack" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Gemini voice"),
            voiceStatus
          ),
          h("div", { class: "settings__field-row" },
            voiceSelect,
            customVoiceInput,
            previewVoiceBtn
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Echo-safe speaker mode"),
            h("span", { class: "t-caption" }, "Mutes mic while Gemini speaks to prevent speaker feedback loops. Turn off on headphones for barge-in.")
          ),
          toggleSwitch(settings.liveChatEchoSafe !== false, (checked) => {
            settings.liveChatEchoSafe = checked;
            save({ liveChatEchoSafe: checked }, "live-chat", status);
          })
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Pause background media during call"),
            h("span", { class: "t-caption" }, "Pauses playing music or videos on start and resumes automatically when the call ends.")
          ),
          toggleSwitch(settings.liveChatPauseMedia !== false, (checked) => {
            settings.liveChatPauseMedia = checked;
            save({ liveChatPauseMedia: checked }, "live-chat", status);
          })
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Screen-share auto-off (seconds)"),
            h("span", { class: "t-caption" }, "Stops screen frames automatically after this limit so Free-tier quota isn't left burning.")
          ),
          maxSecInput
        ),
      ];
    });

    card("paste-file", "Paste as File", (status) => {
      const currentShortcut = settings.pasteFileShortcut || "Alt+Shift+V";
      const pasteShortcutHintText = (sc) => {
        if (sc === "Ctrl+Shift+V") return "Warning: replaces paste-as-plain-text in browsers and Markdown preview in VS Code.";
        if (sc === "Alt+V") return "Warning: may override the View menu in classic apps like Notepad or Office.";
        return "Copy large text, then press this shortcut to attach it as a .txt file.";
      };
      const shortcutBadge = h("span", { class: "code-token" }, formatShortcutLabel(currentShortcut));
      const shortcutHint = h("span", { class: "t-caption" }, pasteShortcutHintText(currentShortcut));

      const presetSelect = h("select", {
        class: "input",
        "aria-label": "Paste as File shortcut preset",
        style: { width: "auto" },
        onchange: async (e) => {
          const val = e.target.value;
          if (!val) return;
          const res = await save({ pasteFileShortcut: val }, "paste-file", status);
          if (res?.pasteFileShortcut) {
            settings.pasteFileShortcut = res.pasteFileShortcut;
            shortcutBadge.textContent = formatShortcutLabel(res.pasteFileShortcut);
            shortcutHint.textContent = pasteShortcutHintText(res.pasteFileShortcut);
          } else {
            if (res) {
              const msg = "Update the Windows app to v0.1.10+ to use Paste as File.";
              shortcutHint.textContent = msg;
              toast({ message: msg });
            }
            presetSelect.value = PASTE_FILE_SHORTCUT_PRESETS.some((p) => p.id === settings.pasteFileShortcut)
              ? settings.pasteFileShortcut
              : "";
          }
        },
      },
        h("option", { value: "", selected: !PASTE_FILE_SHORTCUT_PRESETS.some((p) => p.id === currentShortcut) }, "Custom shortcut"),
        ...PASTE_FILE_SHORTCUT_PRESETS.map((p) =>
          h("option", { value: p.id, selected: p.id === currentShortcut }, p.label)
        )
      );

      const recordBtn = h("button", {
        class: "btn btn--sm",
        type: "button",
        onClick: () => {
          if (isRecordingPasteFileShortcut) {
            stopRecordPasteFileShortcut();
            return;
          }
          stopRecordShortcut(true);
          stopRecordVoiceShortcut(true);
          stopRecordLiveChatShortcut(true);
          stopRecordLiveChatScreenShortcut(true);
          startRecordPasteFileShortcut();
        },
      }, "Record shortcut");

      async function applyRecordedPasteFileShortcut(value) {
        stopRecordPasteFileShortcut();
        const res = await save({ pasteFileShortcut: value }, "paste-file", status);
        if (res?.pasteFileShortcut) {
          settings.pasteFileShortcut = res.pasteFileShortcut;
          shortcutBadge.textContent = formatShortcutLabel(res.pasteFileShortcut);
          presetSelect.value = PASTE_FILE_SHORTCUT_PRESETS.some((p) => p.id === res.pasteFileShortcut)
            ? res.pasteFileShortcut
            : "";
          shortcutHint.textContent = pasteShortcutHintText(res.pasteFileShortcut);
        } else if (res) {
          const msg = "Update the Windows app to v0.1.10+ to use Paste as File.";
          shortcutHint.textContent = msg;
          toast({ message: msg });
        }
      }

      const onRecordPasteKeydown = async (e) => {
        if (!isRecordingPasteFileShortcut || e.repeat) return;
        e.preventDefault();
        e.stopPropagation();
        if (e.key === "Escape") {
          stopRecordPasteFileShortcut();
          return;
        }
        if (isModifierKeyEvent(e)) return;
        const parsed = keyEventToShortcut(e);
        if (!parsed) {
          shortcutHint.textContent = "Use keys with Ctrl/Alt, F1–F24, or Mouse 3/4/5.";
          return;
        }
        if (parsed.error) {
          shortcutHint.textContent = parsed.error;
          return;
        }
        await applyRecordedPasteFileShortcut(parsed.value);
      };

      const onRecordPasteMousedown = async (e) => {
        if (!isRecordingPasteFileShortcut) return;
        const parsed = mouseEventToShortcut(e);
        if (!parsed) return;
        e.preventDefault();
        e.stopPropagation();
        blockAuxMouseNav();
        await applyRecordedPasteFileShortcut(parsed.value);
      };

      const onRecordPasteBlur = () => stopRecordPasteFileShortcut();

      function startRecordPasteFileShortcut() {
        isRecordingPasteFileShortcut = true;
        recordBtn.blur();
        recordBtn.textContent = "Press keys or Mouse 3/4/5...";
        shortcutHint.textContent = "Press keys, click Mouse 3/4/5, or trigger a mouse macro. Esc cancels.";
        request("/api/translate/recording", { method: "POST", body: { active: true } }).catch(() => {});
        window.addEventListener("keydown", onRecordPasteKeydown, true);
        window.addEventListener("mousedown", onRecordPasteMousedown, true);
        window.addEventListener("blur", onRecordPasteBlur);
      }

      stopRecordPasteFileShortcut = (keepDaemonRecording = false) => {
        if (!isRecordingPasteFileShortcut) return;
        isRecordingPasteFileShortcut = false;
        recordBtn.textContent = "Record shortcut";
        shortcutHint.textContent = pasteShortcutHintText(settings.pasteFileShortcut || "Alt+Shift+V");
        window.removeEventListener("keydown", onRecordPasteKeydown, true);
        window.removeEventListener("mousedown", onRecordPasteMousedown, true);
        window.removeEventListener("blur", onRecordPasteBlur);
        if (!keepDaemonRecording) {
          request("/api/translate/recording", { method: "POST", body: { active: false } }).catch(() => {});
        }
      };

      const retentionInput = h("input", {
        class: "input settings__port-input",
        type: "number",
        min: "1",
        max: "168",
        value: String(settings.pasteFileRetentionHours ?? 24),
        "aria-label": "Keep paste files for hours",
        onchange: async () => {
          const val = Math.min(168, Math.max(1, Math.round(Number(retentionInput.value) || 24)));
          retentionInput.value = String(val);
          settings.pasteFileRetentionHours = val;
          await save({ pasteFileRetentionHours: val }, "paste-file", status);
        },
      });

      return [
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Paste clipboard text as a .txt file"),
            h("span", { class: "t-caption" }, "Saves large text locally and attaches it via Ctrl+V instead of pasting inline. Password clips pass through untouched.")
          ),
          toggleSwitch(settings.pasteFileEnabled !== false, (checked) => {
            settings.pasteFileEnabled = checked;
            save({ pasteFileEnabled: checked }, "paste-file", status);
          })
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Shortcut"),
            shortcutHint
          ),
          h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
            shortcutBadge,
            presetSelect,
            recordBtn
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "When app doesn't accept files"),
            h("span", { class: "t-caption" }, "Pastes the saved file path in terminals (like Claude Code) and classic editors.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Paste as File fallback" },
            ...[
              { id: "atpath", label: "@Path" },
              { id: "path", label: "Path" },
              { id: "none", label: "Off" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "pasteFileFallback",
                  value: opt.id,
                  checked: (settings.pasteFileFallback || "atpath") === opt.id,
                  onchange: () => {
                    settings.pasteFileFallback = opt.id;
                    save({ pasteFileFallback: opt.id }, "paste-file", status);
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Keep temp files (hours)"),
            h("span", { class: "t-caption" }, "Auto-cleaned from %LOCALAPPDATA%\\Mentions\\pastes (200 MB cap).")
          ),
          retentionInput
        )
      ];
    });

    card("sounds", "Sound Cues", (status) => {
      const triggerPreview = (cue) => {
        request("/api/sound/preview", { method: "POST", body: { cue } }).catch(() => {});
      };
      const curVol = Number.isFinite(Number(settings.soundVolume))
        ? Math.min(100, Math.max(0, Math.round(Number(settings.soundVolume))))
        : 65;
      const volLabel = h("span", { class: "code-token", style: { minWidth: "42px", textAlign: "right" } }, `${curVol}%`);
      const volRange = h("input", {
        type: "range",
        min: "0",
        max: "100",
        step: "5",
        value: String(curVol),
        "aria-label": "Sound cue volume",
        style: { width: "140px" },
        onInput: () => {
          volLabel.textContent = `${volRange.value}%`;
        },
        onchange: async () => {
          const val = Math.min(100, Math.max(0, Math.round(Number(volRange.value) || 0)));
          settings.soundVolume = val;
          const res = await save({ soundVolume: val }, "sounds", status);
          if (res && val > 0) triggerPreview("live_start");
        },
      });

      return [
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Play procedural cues"),
            h("span", { class: "t-caption" }, "Synthesized in memory with zero audio files. Keeps @typing quiet unless set to All actions.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Sound cue scope" },
            ...[
              { id: "voice_live", label: "Voice & Live" },
              { id: "all", label: "All actions" },
              { id: "off", label: "Off" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "soundScope",
                  value: opt.id,
                  checked: (settings.soundScope || "voice_live") === opt.id,
                  onchange: async () => {
                    settings.soundScope = opt.id;
                    const res = await save({ soundScope: opt.id }, "sounds", status);
                    if (res && opt.id !== "off") triggerPreview("live_start");
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Tone style"),
            h("span", { class: "t-caption" }, "Choose the synthesized acoustic timbre for every cue.")
          ),
          h("div", { class: "segmented", role: "radiogroup", "aria-label": "Sound tone style" },
            ...[
              { id: "metallic", label: "Metallic" },
              { id: "glass", label: "Soft Glass" },
              { id: "minimal", label: "Minimal" },
            ].map((opt) =>
              h("label", null,
                h("input", {
                  type: "radio",
                  name: "soundStyle",
                  value: opt.id,
                  checked: (settings.soundStyle || "metallic") === opt.id,
                  onchange: async () => {
                    settings.soundStyle = opt.id;
                    const res = await save({ soundStyle: opt.id }, "sounds", status);
                    if (res) triggerPreview("live_start");
                  },
                }),
                h("span", null, opt.label)
              )
            )
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Volume"),
            h("span", { class: "t-caption" }, "Peak-limited to prevent harsh speaker clicks.")
          ),
          h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center" } },
            volRange,
            volLabel
          )
        ),
        h("div", { class: "settings__row" },
          h("div", { class: "settings__row-text" },
            h("span", { class: "t-body" }, "Test cues"),
            h("span", { class: "t-caption" }, "Preview distinct tones for start, screen share, actions, and errors.")
          ),
          h("div", { style: { display: "flex", gap: "var(--space-2)", flexWrap: "wrap" } },
            ...[
              { cue: "live_start", label: "Live On" },
              { cue: "screen_on", label: "Screen On" },
              { cue: "action", label: "Action" },
              { cue: "error", label: "Error" },
            ].map((item) =>
              h("button", {
                class: "btn btn--sm",
                type: "button",
                onClick: () => triggerPreview(item.cue),
              }, item.label)
            )
          )
        ),
      ];
    });

    card("startup", "Startup & Privacy", (status) => [
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Launch Mentions when I sign in"),
          h("span", { class: "t-caption" }, "Starts the Windows tray app automatically on sign-in.")
        ),
        toggleSwitch(settings.autostart, (checked) => {
          settings.autostart = checked;
          save({ autostart: checked }, "startup", status);
        })
      ),
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Auto-update Windows app"),
          h("span", { class: "t-caption" }, "Downloads and installs verified updates automatically.")
        ),
        toggleSwitch(settings.autoUpdate !== false, (checked) => {
          settings.autoUpdate = checked;
          save({ autoUpdate: checked }, "startup", status);
        })
      ),
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Local command storage"),
          h("span", { class: "t-caption" }, "Saved only on this PC. Nothing is ever uploaded.")
        ),
        h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
          h("span", { class: "code-token" }, "%APPDATA%\\Mentions\\commands.json"),
          h("button", {
            class: "btn btn--sm",
            type: "button",
            onClick: async () => {
              try {
                await navigator.clipboard.writeText("%APPDATA%\\Mentions\\commands.json");
                toast({ message: "Path copied." });
              } catch {}
            },
          }, "Copy path")
        )
      )
    ]);

    const importFileInput = h("input", { id: "import-file", type: "file", accept: "application/json", hidden: true, onchange: onImport });

    card("data", "Backup & Data", () => [
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "Commands backup"),
          h("span", { class: "t-caption" }, `Currently ${state.commands.length} saved commands on this PC.`)
        ),
        h("div", { style: { display: "flex", gap: "var(--space-2)", flexWrap: "wrap" } },
          h("button", { class: "btn btn--sm", type: "button", onClick: exportJSON }, "Export JSON"),
          h("button", { class: "btn btn--sm", type: "button", onClick: () => importFileInput.click() }, "Import JSON"),
          importFileInput
        )
      )
    ]);

    card("pairing", "Paired browsers", () => [
      h("div", { class: "settings__row" },
        h("div", { class: "settings__row-text" },
          h("span", { class: "t-body" }, "This browser is paired"),
          h("span", { class: "t-caption" }, "Revoking locks all connected tabs until paired again from the tray.")
        ),
        h("button", { class: "btn btn--sm btn--danger", type: "button", onClick: revokeAll }, "Revoke all browsers")
      )
    ]);

    const versionStatusSlot = h("span", { class: "t-caption" }, "Checking for updates...");
    const lastUpdateSlot = h("span", { class: "t-caption" }, "—");

    function renderLastUpdate(info) {
      const ver = (info?.lastUpdatedVersion || settings?.lastUpdatedVersion || "").replace(/^v/i, "");
      const from = (info?.lastUpdatedFrom || settings?.lastUpdatedFrom || "").replace(/^v/i, "");
      const at = info?.lastUpdatedAt || settings?.lastUpdatedAt || "";
      const when = formatDateTime(at);
      if (!ver && !when) {
        lastUpdateSlot.textContent = "—";
        return;
      }
      const verText = from && ver && from !== ver ? `v${from} → v${ver}` : (ver ? `v${ver}` : "");
      lastUpdateSlot.textContent = [verText, when].filter(Boolean).join(" · ");
    }
    renderLastUpdate(state.health?.update);

    card("diagnostics", "Diagnostics", () => [
      h("dl", { style: { display: "grid", gridTemplateColumns: "max-content 1fr", gap: "var(--space-2) var(--space-5)", fontSize: "var(--fs-label)", alignItems: "center" } },
        dt("App version"), dd(state.health?.daemonVersion || "—"),
        dt("Update status"), dd(versionStatusSlot),
        dt("Last update"), dd(lastUpdateSlot),
        dt("API version"), dd(state.health?.apiVersion || "—"),
        dt("Hook active"), dd(state.health?.hookActive ? "Yes" : "No"),
        dt("State"), dd(state.health?.state || "—")
      ),
      h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
        h("button", { class: "btn btn--sm", type: "button", onClick: copyDiagnostics }, "Copy diagnostics"),
        h("button", { class: "btn btn--sm", type: "button", onClick: checkUpdateStatus }, "Check for updates")
      )
    ]);

    const leftIds = ["expansion", "translation", "sounds", "startup", "data"];
    const rightIds = ["voice", "live-chat", "paste-file", "connection", "pairing", "diagnostics"];
    const pick = (ids) => ids.map((id) => cards.get(id)).filter(Boolean);

    container.replaceChildren(
      h("h1", { id: "settings-h", class: "t-headline" }, "Settings"),
      h("div", { class: "settings__grid" },
        h("div", { class: "settings__col" }, ...pick(leftIds)),
        h("div", { class: "settings__col" }, ...pick(rightIds))
      )
    );

    if (loadErr) {
      toast({ message: "Showing last known settings." });
    }

    async function testConnection() {
      const started = performance.now();
      try {
        await request("/api/health", { auth: false, timeout: 1500 });
        const ms = Math.max(1, Math.round(performance.now() - started));
        toast({ message: `Connected in ${ms}ms.` });
      } catch {
        toast({ message: "Windows app didn't respond." });
      }
    }

    async function restartDaemon() {
      try {
        await request("/api/daemon/restart", { method: "POST" });
        toast({ message: "Restarting Windows app..." });
        setTimeout(() => probeHealth(), 1000);
      } catch {
        toast({ message: "Couldn't restart the app." });
      }
    }

    async function checkUpdateStatus() {
      versionStatusSlot.textContent = "Checking for updates...";
      try {
        const upd = await request("/api/update/check", { method: "POST", timeout: 15000 });
        renderLastUpdate(upd);
        const latestTag = (upd?.availableVersion || "").replace(/^v/, "");
        const current = (state.health?.daemonVersion || "").replace(/^v/, "");
        if (upd?.installing) {
          versionStatusSlot.textContent = latestTag ? `Installing v${latestTag}...` : "Installing update...";
        } else if (upd?.lastError) {
          versionStatusSlot.textContent = upd.lastError;
        } else if (latestTag && current && isNewerVersion(latestTag, current)) {
          versionStatusSlot.replaceChildren(
            h("span", { style: { color: "var(--warning)", fontWeight: "600" } }, `v${latestTag} available (current: v${current})`),
            h("button", {
              type: "button",
              class: "btn btn--sm btn--primary",
              style: { marginLeft: "var(--space-2)" },
              onClick: async (e) => {
                e.currentTarget.disabled = true;
                e.currentTarget.textContent = "Updating...";
                try {
                  await request("/api/update/install", { method: "POST" });
                  toast({ message: `Updating to v${latestTag}...` });
                } catch {
                  toast({ message: "Couldn't start update." });
                }
              },
            }, `Install v${latestTag}`),
            h("a", {
              href: DOWNLOAD_URL,
              target: "_blank",
              rel: "noopener",
              class: "btn btn--sm",
              style: { marginLeft: "var(--space-2)" },
            }, "Download .exe")
          );
        } else {
          versionStatusSlot.replaceChildren(
            h("span", { style: { color: "var(--success)" } }, current ? `Up to date (v${current})` : "Up to date")
          );
        }
      } catch {
        versionStatusSlot.textContent = "Could not check for updates.";
      }
    }

    checkUpdateStatus();

    async function exportJSON() {
      try {
        const data = await request("/api/commands/export");
        const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
        const url = URL.createObjectURL(blob);
        const a = h("a", { href: url, download: `mentions-${Date.now()}.json`, onClick: (e) => e.stopPropagation() });
        document.body.append(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
      } catch { toast({ message: "Couldn't export commands." }); }
    }

    async function onImport(e) {
      const file = e.target.files?.[0];
      e.target.value = "";
      if (!file) return;
      try {
        const text = await file.text();
        const bundle = JSON.parse(text);
        await request("/api/commands/import", { method: "POST", body: bundle });
        const updated = await request("/api/commands");
        if (Array.isArray(updated?.commands)) set("commands", updated.commands);
        toast({ message: "Commands imported." });
        announce("Commands imported.");
      } catch { toast({ message: "Import failed — file didn't validate." }); }
    }

    function revokeAll() {
      confirmDialog({
        title: "Revoke all paired browsers?",
        body: "This browser will lock immediately until you pair again using the tray code.",
        confirmLabel: "Revoke all",
        danger: true,
        onConfirm: async () => {
          try { await request("/api/pair/revoke-all", { method: "POST" }); } catch {}
          tokenClear(location.origin);
          set("commands", []);
          set("health", { ...(state.health || {}), state: "unpaired", requiresPairing: true });
        },
      });
    }

    async function copyDiagnostics() {
      let liveAudio = state.health?.liveAudio || null;
      try {
        const fresh = await request("/api/live/diagnostics", { timeout: 2000 });
        if (fresh) liveAudio = fresh;
      } catch {}
      const text = JSON.stringify({ health: state.health, liveAudio, settings }, null, 2);
      try { await navigator.clipboard.writeText(text); toast({ message: "Diagnostics copied." }); } catch { toast({ message: "Couldn't copy." }); }
    }

    function dt(t) { return h("dt", { style: { color: "var(--on-surface-variant)" } }, t); }
    function dd(v) { return h("dd", { style: { fontFamily: "var(--font-mono)" } }, v instanceof Node ? v : String(v)); }

    return {
      title: "Settings",
      unmount() {
        stopRecordShortcut();
        stopRecordVoiceShortcut();
        stopRecordPasteFileShortcut();
        stopRecordLiveChatShortcut();
        stopRecordLiveChatScreenShortcut();
      },
    };
  },
};

route("/settings", screen);

export default screen;