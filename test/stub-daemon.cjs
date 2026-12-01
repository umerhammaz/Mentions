1-

let state = {
  port: PORT,
  terminator: "space",
  restoreClipboard: true,
  injectionFallback: "clipboard",
  autostart: false,
  statsEnabled: false,
  paused: false,
};

let state = {
  port: PORT,
  terminator: "space",
  restoreClipboard: true,
  injectionFallback: "clipboard",
  autostart: false,
  statsEnabled: false,
  paused: false,
  translateEnabled: true,
  translateShortcut: "Ctrl+Alt+T",
  translateTargetLang: "en",
  translateMode: "smart",
  translateShowFeedback: true,
};

2-

  if (p === "/api/pair/revoke-all" && req.method === "POST") return send(res, 204);

  if (p === "/api/translate/test" && req.method === "POST") {
    const body = await readBody(req) || {};
    const text = String(body.text || "").trim();
    if (!text) return send(res, 422, { code: "E_TRANSLATE", message: "No text to translate" });
    return send(res, 200, { translatedText: `[stub:${body.to || state.translateTargetLang}] ${text}`, from: "auto", to: body.to || state.translateTargetLang, cached: false, latencyMs: 12 });
  }
  if (p === "/api/translate/recording" && req.method === "POST") return send(res, 204);
  if (p === "/api/pair/revoke-all" && req.method === "POST") return send(res, 204);