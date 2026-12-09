import { h, useIcon, bindScrollCue } from "../dom.js";
import { state, set, emit, commandBodyCache } from "../store.js";
import { request, ApiError } from "../api.js";
import { navigate } from "../router.js";
import { field, primaryButton, confirmDialog, toast, truncate, formatNum, formatDate } from "../ui.js";
import { focusFirstInvalid, announce } from "../a11y.js";

const TRIGGER_RE = /^@[a-z0-9_-]{1,31}$/;
const MAX_TEXT = 65536;
const FAST_PREVIEW_LIMIT = 4000;
const MAX_DIFF_CELLS = 120000;
const META_DEBOUNCE_MS = 140;
const PREVIEW_DEBOUNCE_MS = 180;
const MAX_TEXT_LABEL = formatNum(MAX_TEXT);

function countTextStats(str) {
  const len = str.length;
  if (len === 0) return { len: 0, lines: 0, words: 0 };
  let lines = 1;
  let words = 0;
  let inWord = false;
  for (let i = 0; i < len; i++) {
    const c = str.charCodeAt(i);
    if (c === 10) {
      lines++;
      inWord = false;
    } else if (c === 13) {
      lines++;
      inWord = false;
      if (i + 1 < len && str.charCodeAt(i + 1) === 10) i++;
    } else if (c === 32 || c === 9 || c === 11 || c === 12 || c === 160) {
      inWord = false;
    } else if (!inWord) {
      words++;
      inWord = true;
    }
  }
  return { len, lines, words };
}

function normalizeTrigger(raw) {
  const cleaned = String(raw || "").trim().replace(/^@+/, "").toLowerCase();
  return cleaned ? `@${cleaned}` : "@";
}

function terminatorName() {
  const t = state.settings?.terminator;
  if (t === "enter") return "Enter";
  if (t === "tab") return "Tab";
  return "Space";
}

function splitLines(text) {
  return String(text || "").replace(/\r\n|\r/g, "\n").split("\n");
}

function diffLines(oldText, newText) {
  const a = splitLines(oldText);
  const b = splitLines(newText);
  let p = 0;
  const minLen = Math.min(a.length, b.length);
  while (p < minLen && a[p] === b[p]) p++;
  let s = 0;
  while (s < minLen - p && a[a.length - 1 - s] === b[b.length - 1 - s]) s++;

  const aMid = a.slice(p, a.length - s);
  const bMid = b.slice(p, b.length - s);
  const lines = [];
  for (let i = 0; i < p; i++) lines.push({ type: "ctx", text: a[i] });

  if (aMid.length === 0 && bMid.length === 0) {
    for (let i = a.length - s; i < a.length; i++) lines.push({ type: "ctx", text: a[i] });
    return { lines, added: 0, removed: 0, fallback: false };
  }

  const m = aMid.length;
  const n = bMid.length;
  if (m * n > MAX_DIFF_CELLS) {
    for (const text of aMid) lines.push({ type: "del", text });
    for (const text of bMid) lines.push({ type: "add", text });
    for (let i = a.length - s; i < a.length; i++) lines.push({ type: "ctx", text: a[i] });
    return { lines, added: n, removed: m, fallback: true };
  }

  const cols = n + 1;
  const dp = new Uint32Array((m + 1) * cols);
  for (let i = m - 1; i >= 0; i--) {
    const row = i * cols;
    const nextRow = (i + 1) * cols;
    for (let j = n - 1; j >= 0; j--) {
      if (aMid[i] === bMid[j]) {
        dp[row + j] = dp[nextRow + j + 1] + 1;
      } else {
        const down = dp[nextRow + j];
        const right = dp[row + j + 1];
        dp[row + j] = down >= right ? down : right;
      }
    }
  }

  let i = 0;
  let j = 0;
  let added = 0;
  let removed = 0;
  while (i < m && j < n) {
    if (aMid[i] === bMid[j]) {
      lines.push({ type: "ctx", text: aMid[i] });
      i++;
      j++;
    } else if (dp[(i + 1) * cols + j] >= dp[i * cols + j + 1]) {
      lines.push({ type: "del", text: aMid[i] });
      removed++;
      i++;
    } else {
      lines.push({ type: "add", text: bMid[j] });
      added++;
      j++;
    }
  }
  while (i < m) {
    lines.push({ type: "del", text: aMid[i++] });
    removed++;
  }
  while (j < n) {
    lines.push({ type: "add", text: bMid[j++] });
    added++;
  }
  for (let k = a.length - s; k < a.length; k++) lines.push({ type: "ctx", text: a[k] });
  return { lines, added, removed, fallback: false };
}

export async function renderEditor({ root, params }, { mode }) {
  const isNew = mode === "new";
  const container = h("section", { class: "editor", "aria-labelledby": "editor-h" });
  root.replaceChildren(container);

  if (state.commands.length === 0) {
    try {
      const data = await request("/api/commands?view=summary");
      if (Array.isArray(data?.commands)) set("commands", data.commands);
    } catch {}
  }

  let existing = !isNew ? state.commands.find((c) => c.id === params.id) : null;
  if (!isNew && (!existing || typeof existing.text !== "string")) {
    try {
      const fetched = await request(`/api/commands/${encodeURIComponent(params.id)}`);
      if (fetched?.id) {
        existing = fetched;
        commandBodyCache.set(fetched.id, fetched.text || "");
      }
    } catch {
      existing = null;
    }
  }

  if (!isNew && !existing) {
    container.replaceChildren(
      h("div", { class: "settings__card", style: { maxWidth: "480px" } },
        h("h1", { id: "editor-h", class: "t-title" }, "Command not found"),
        h("p", { class: "t-body", style: { color: "var(--on-surface-variant)" } }, "This command may have been deleted."),
        h("div", null, h("a", { class: "btn btn--primary", href: "/" }, "Back to Commands"))
      )
    );
    return { title: "Command not found", unmount() {} };
  }

  const draft = {
    trigger: existing?.trigger || "@",
    text: existing?.text || "",
    group: existing?.group || "",
    enabled: existing?.enabled ?? true,
  };

  set("ui", { ...state.ui, dirty: false });

  let isFullScreen = false;
  let activeTab = "write";
  let showFullPreview = false;
  let metaTimer = 0;
  let previewTimer = 0;
  let historyVersions = null;
  let historyLoading = false;
  let historyError = null;
  let selectedRev = null;
  let historyDiffMode = "current";

  const existingGroups = Array.from(
    new Set(state.commands.map((c) => (c.group || "").trim()).filter(Boolean))
  ).sort((a, b) => a.localeCompare(b));

  const onBeforeUnload = (e) => {
    if (state.ui.dirty) {
      e.preventDefault();
      e.returnValue = "";
    }
  };
  window.addEventListener("beforeunload", onBeforeUnload);

  const heading = isNew ? "Create command" : `Edit ${existing.trigger}`;
  const dirtyBadge = h("span", { class: "editor__dirty", hidden: true }, "Unsaved changes");
  const triggerErrSlot = h("div");
  const textErrSlot = h("div");
  const hintTrigEl = h("span", { class: "code-token" });
  const hintTailNode = document.createTextNode("");
  const hintLine = h("div", { class: "editor__hint" }, "Type ", hintTrigEl, hintTailNode);
  const previewHost = h("div", { class: "preview", hidden: true });
  const syncPreviewCue = bindScrollCue(previewHost);
  const historyHost = h("div", { class: "history", hidden: true });
  const previewMoreSlot = h("div", { hidden: true });
  const panesHost = h("div", { class: "editor__panes" });
  const statsLabel = h("span", { class: "t-caption t-mono" });

  const triggerInput = h("input", {
    id: "trigger",
    class: "input",
    type: "text",
    value: draft.trigger.replace(/^@+/, ""),
    maxlength: "31",
    placeholder: "sig",
    spellcheck: "false",
    autocomplete: "off",
    autocapitalize: "off",
    onInput: (e) => {
      const stripped = e.target.value.replace(/^@+/, "").toLowerCase();
      if (e.target.value !== stripped) e.target.value = stripped;
      draft.trigger = stripped ? `@${stripped}` : "@";
      markDirty();
      updateLiveMeta();
      const err = triggerError();
      if (triggerInput.getAttribute("aria-invalid") === "true" || !err) setFieldError("trigger", err);
    },
    onBlur: () => {
      const err = triggerError();
      setFieldError("trigger", err);
      if (err) announce(err);
    },
  });

  const textArea = h("textarea", {
    id: "text",
    class: "textarea",
    rows: "14",
    placeholder: "Write the exact text to paste...",
    spellcheck: "false",
    autocomplete: "off",
    autocorrect: "off",
    autocapitalize: "off",
    onInput: () => {
      markDirty();
      scheduleMetaUpdate();
      if (textArea.getAttribute("aria-invalid") === "true") {
        const len = textArea.value.length;
        if (len > 0 && len <= MAX_TEXT) setFieldError("text", null);
      }
    },
    onBlur: () => {
      syncTextFromInput();
      const err = textError();
      setFieldError("text", err);
      if (err) announce(err);
    },
  });
  textArea.value = draft.text;

  const groupDatalist = h("datalist", { id: "existing-groups" },
    ...existingGroups.map((g) => h("option", { value: g }))
  );

  const groupInput = h("input", {
    id: "group",
    class: "input",
    type: "text",
    list: "existing-groups",
    placeholder: "e.g. Email, Work, Prompts",
    value: draft.group,
    onInput: (e) => {
      draft.group = e.target.value;
      markDirty();
    },
  });

  const enabledSwitch = h("label", { class: "switch" },
    h("input", {
      type: "checkbox",
      checked: draft.enabled,
      onchange: (e) => {
        draft.enabled = e.target.checked;
        markDirty();
      },
    }),
    h("span", { class: "switch__track" }),
    h("span", { class: "t-body" }, "Expands when typed")
  );

  const writeTabBtn = h("button", {
    type: "button",
    class: "editor__tab",
    role: "tab",
    "aria-selected": "true",
    onClick: () => switchTab("write"),
  }, "Write");

  const splitTabBtn = h("button", {
    type: "button",
    class: "editor__tab",
    role: "tab",
    "aria-selected": "false",
    onClick: () => switchTab("split"),
  }, "Split");

  const previewTabBtn = h("button", {
    type: "button",
    class: "editor__tab",
    role: "tab",
    "aria-selected": "false",
    onClick: () => switchTab("preview"),
  }, "Preview");

  const historyTabBtn = !isNew
    ? h("button", {
        type: "button",
        class: "editor__tab",
        role: "tab",
        "aria-selected": "false",
        onClick: () => switchTab("history"),
      }, "History")
    : null;

  const fullScreenBtn = h("button", {
    type: "button",
    class: "btn btn--sm",
    onClick: () => {
      isFullScreen = !isFullScreen;
      container.classList.toggle("editor--full", isFullScreen);
      fullScreenBtn.textContent = isFullScreen ? "Exit full screen" : "Full screen";
      textArea.focus();
    },
  }, "Full screen");

  const copyPromptBtn = h("button", {
    type: "button",
    class: "btn btn--sm",
    onClick: async () => {
      syncTextFromInput();
      try {
        await navigator.clipboard.writeText(draft.text);
        toast({ message: "Prompt copied." });
      } catch {
        toast({ message: "Couldn't copy prompt." });
      }
    },
  }, "Copy prompt");

  const submitBtn = primaryButton(isNew ? "Create command" : "Save changes", null, { type: "submit" });

  const triggerField = field({
    id: "trigger",
    label: "Trigger",
    help: "Lowercase letters, numbers, - and _, up to 31 characters after @.",
    required: true,
    control: h("div", { class: "input-affix" }, h("span", { class: "input-affix__prefix" }, "@"), triggerInput),
  });
  triggerField.append(triggerErrSlot);

  const groupChips = existingGroups.length > 0
    ? h("div", { class: "editor__group-tags" },
        ...existingGroups.slice(0, 6).map((g) =>
          h("button", {
            type: "button",
            class: "tag-btn",
            onClick: () => {
              groupInput.value = g;
              draft.group = g;
              markDirty();
            },
          }, g)
        )
      )
    : null;

  const groupField = field({
    id: "group",
    label: "Group",
    help: "Optional label to group commands.",
    optional: true,
    control: h("div", { style: { display: "flex", flexDirection: "column", gap: "var(--space-2)" } },
      groupInput,
      groupDatalist,
      groupChips
    ),
  });

  const editorToolbar = h("div", { class: "editor__toolbar" },
    h("div", { class: "editor__tabs", role: "tablist", "aria-label": "Editor mode" }, writeTabBtn, splitTabBtn, previewTabBtn, historyTabBtn),
    h("div", { style: { display: "flex", gap: "var(--space-2)", alignItems: "center", flexWrap: "wrap" } },
      copyPromptBtn,
      fullScreenBtn
    )
  );

  panesHost.append(textArea, previewHost, historyHost);

  const textField = field({
    id: "text",
    label: "Preset text",
    help: "Saved exactly as typed, including spaces and line breaks.",
    required: true,
    control: h("div", { style: { display: "flex", flexDirection: "column", gap: "var(--space-2)" } },
      editorToolbar,
      panesHost,
      previewMoreSlot
    ),
  });
  textField.append(textErrSlot);

  const form = h("form", { class: "editor__form", novalidate: true, onSubmit },
    h("div", { class: "editor__meta-row" }, triggerField, groupField),
    hintLine,
    textField,
    h("div", { style: { display: "flex", justifyContent: "space-between", alignItems: "center", gap: "var(--space-3)", flexWrap: "wrap" } },
      statsLabel,
      enabledSwitch
    ),
    h("div", { class: "editor__actions" },
      !isNew ? h("button", {
        class: "btn btn--danger",
        type: "button",
        style: { marginInlineEnd: "auto" },
        onClick: onDelete,
      }, "Delete command") : null,
      h("a", { class: "btn", href: "/" }, "Cancel"),
      submitBtn
    )
  );

  const head = h("header", { class: "editor__head" },
    h("div", { class: "editor__title-row" },
      h("h1", { id: "editor-h", class: "t-headline" }, heading),
      dirtyBadge
    ),
    h("a", { class: "btn", href: "/" }, "Back to Commands")
  );

  container.replaceChildren(head, form);
  updateLiveMeta();
  if (!isNew && new URLSearchParams(location.search).get("tab") === "history") {
    switchTab("history");
  }

  const onKeyDown = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
      e.preventDefault();
      form.requestSubmit();
    } else if (e.key === "Escape" && isFullScreen) {
      isFullScreen = false;
      container.classList.remove("editor--full");
      fullScreenBtn.textContent = "Full screen";
    }
  };
  document.addEventListener("keydown", onKeyDown);

  function syncTextFromInput() {
    draft.text = textArea.value;
  }

  function markDirty() {
    dirtyBadge.hidden = false;
    if (!state.ui.dirty) set("ui", { ...state.ui, dirty: true });
  }

  function updateLiveMeta() {
    const val = textArea.value;
    const { len, lines, words } = countTextStats(val);
    statsLabel.textContent = `Lines: ${formatNum(lines)} · Words: ${formatNum(words)} · Chars: ${formatNum(len)} / ${MAX_TEXT_LABEL}`;
    statsLabel.style.color = len > MAX_TEXT ? "var(--danger)" : len > 55000 ? "var(--warning)" : "var(--on-surface-variant)";

    const trig = normalizeTrigger(draft.trigger);
    const term = terminatorName();
    const nextTrig = trig === "@" ? "@trigger" : trig;
    if (hintTrigEl.textContent !== nextTrig) hintTrigEl.textContent = nextTrig;
    hintTailNode.nodeValue = ` + ${term} → pastes ${formatNum(lines)} ${lines === 1 ? "line" : "lines"} (${formatNum(len)} chars)`;
  }

  function scheduleMetaUpdate() {
    clearTimeout(metaTimer);
    metaTimer = setTimeout(() => {
      metaTimer = 0;
      updateLiveMeta();
    }, META_DEBOUNCE_MS);
    if (activeTab === "split") {
      clearTimeout(previewTimer);
      previewTimer = setTimeout(() => {
        previewTimer = 0;
        if (activeTab === "split") {
          draft.text = textArea.value;
          renderPreviewNow();
        }
      }, PREVIEW_DEBOUNCE_MS);
    }
  }

  async function loadHistory(force = false) {
    if (isNew || historyLoading || (!force && historyVersions !== null)) return;
    historyLoading = true;
    historyError = null;
    renderHistory();
    try {
      const res = await request(`/api/commands/${encodeURIComponent(existing.id)}/history`);
      historyVersions = Array.isArray(res?.versions) ? res.versions : [];
      if (historyTabBtn) {
        historyTabBtn.textContent = historyVersions.length > 0 ? `History (${historyVersions.length})` : "History";
      }
      if (historyVersions.length > 0 && !historyVersions.some((v) => v.rev === selectedRev)) {
        selectedRev = historyVersions[0].rev;
      }
    } catch {
      historyError = "Couldn't load version history.";
    } finally {
      historyLoading = false;
      if (activeTab === "history") renderHistory();
    }
  }

  async function executeRestore(ver) {
    try {
      const res = await request(
        `/api/commands/${encodeURIComponent(existing.id)}/history/${encodeURIComponent(ver.rev)}/restore`,
        { method: "POST" }
      );
      const updated = res?.command;
      if (!updated) return;
      existing = updated;
      draft.text = updated.text || "";
      textArea.value = draft.text;
      commandBodyCache.set(updated.id, draft.text);
      const summary = {
        id: updated.id,
        trigger: updated.trigger,
        enabled: updated.enabled,
        ...(updated.group ? { group: updated.group } : {}),
        preview: truncate(draft.text, 72),
        lines: draft.text ? draft.text.split("\n").length : 0,
        words: draft.text.trim() ? draft.text.trim().split(/\s+/).length : 0,
        chars: draft.text.length,
        createdAt: updated.createdAt,
        updatedAt: updated.updatedAt,
      };
      set("commands", state.commands.map((c) => c.id === updated.id ? summary : c));
      set("ui", { ...state.ui, dirty: false });
      dirtyBadge.hidden = true;
      if (Array.isArray(res?.versions)) {
        historyVersions = res.versions;
        if (historyTabBtn) {
          historyTabBtn.textContent = historyVersions.length > 0 ? `History (${historyVersions.length})` : "History";
        }
      }
      updateLiveMeta();
      emit("commands:changed");
      toast({ message: `Restored v${ver.rev}. Previous text saved in history.` });
      announce(`Restored version ${ver.rev}.`);
      switchTab("write");
    } catch {
      toast({ message: "Couldn't restore version." });
    }
  }

  function requestRestore(ver) {
    if (state.ui.dirty) {
      confirmDialog({
        title: `Restore v${ver.rev}?`,
        body: "Unsaved changes in the editor will be replaced. Your last saved version will remain in history.",
        confirmLabel: `Restore v${ver.rev}`,
        onConfirm: () => executeRestore(ver),
      });
    } else {
      executeRestore(ver);
    }
  }

  function renderHistory() {
    if (historyLoading) {
      historyHost.replaceChildren(
        h("div", { class: "history__empty" }, h("span", { class: "t-caption" }, "Loading version history..."))
      );
      return;
    }
    if (historyError) {
      historyHost.replaceChildren(
        h("div", { class: "history__empty" },
          h("p", { class: "t-body", style: { color: "var(--on-surface-variant)" } }, historyError),
          h("button", { class: "btn btn--sm", type: "button", onClick: () => loadHistory(true) }, "Retry")
        )
      );
      return;
    }
    if (!historyVersions || historyVersions.length === 0) {
      historyHost.replaceChildren(
        h("div", { class: "history__empty" },
          h("p", { class: "t-body", style: { color: "var(--on-surface-variant)" } },
            "No previous versions yet. Saving changes to text or trigger automatically keeps up to 30 versions."
          )
        )
      );
      return;
    }

    let idx = historyVersions.findIndex((v) => v.rev === selectedRev);
    if (idx === -1) {
      idx = 0;
      selectedRev = historyVersions[0].rev;
    }
    const ver = historyVersions[idx];
    const nextNewer = idx > 0 ? historyVersions[idx - 1] : null;
    const compareTargetText = historyDiffMode === "next" && nextNewer ? nextNewer.text : textArea.value;
    const compareTargetLabel = historyDiffMode === "next" && nextNewer ? `v${nextNewer.rev}` : "Current";

    const listEl = h("div", { class: "history__list", role: "listbox", "aria-label": "Saved versions" },
      ...historyVersions.map((item) => {
        const lineCount = item.text ? splitLines(item.text).length : 0;
        const charDelta = (textArea.value || "").length - (item.text || "").length;
        const deltaText = charDelta === 0 ? "same size" : `${charDelta > 0 ? "+" : ""}${formatNum(charDelta)}c`;
        return h("button", {
          type: "button",
          role: "option",
          class: "history__item",
          "aria-selected": item.rev === ver.rev ? "true" : "false",
          onClick: () => {
            selectedRev = item.rev;
            renderHistory();
          },
        },
          h("div", { class: "history__item-top" },
            h("span", { class: "code-token" }, `v${item.rev}`),
            h("span", { class: "t-caption" }, formatDate(item.savedAt) || "saved")
          ),
          h("div", { class: "t-caption t-mono" },
            `${formatNum(lineCount)}L · ${deltaText}${item.trigger !== draft.trigger ? ` · ${item.trigger}` : ""}`
          )
        );
      })
    );

    const diffEl = h("div", { class: "history__diff" });
    let summaryText = "";

    if (historyDiffMode === "raw") {
      summaryText = `${formatNum(splitLines(ver.text).length)} lines · ${formatNum(ver.text.length)} chars`;
      diffEl.append(h("pre", { class: "history__raw" }, ver.text || "(empty)"));
    } else {
      const diff = diffLines(ver.text, compareTargetText);
      summaryText = diff.added === 0 && diff.removed === 0
        ? `No line changes vs ${compareTargetLabel}`
        : `+${formatNum(diff.added)} / -${formatNum(diff.removed)} lines vs ${compareTargetLabel}${diff.fallback ? " (block view)" : ""}`;
      for (const row of diff.lines) {
        const mark = row.type === "add" ? "+" : row.type === "del" ? "-" : " ";
        diffEl.append(
          h("div", { class: `diff-line diff-line--${row.type}` },
            h("span", { class: "diff-line__mark", "aria-hidden": "true" }, mark),
            h("span", { class: "diff-line__text" }, row.text || " ")
          )
        );
      }
    }

    const modeSwitch = h("div", { class: "segmented", role: "radiogroup", "aria-label": "Comparison mode" },
      ...[
        { id: "current", label: "vs Current" },
        { id: "next", label: "vs Next" },
        { id: "raw", label: "Raw" },
      ].map((opt) =>
        h("label", null,
          h("input", {
            type: "radio",
            name: "historyDiffMode",
            value: opt.id,
            checked: historyDiffMode === opt.id,
            onchange: () => {
              historyDiffMode = opt.id;
              renderHistory();
            },
          }),
          h("span", null, opt.label)
        )
      )
    );

    const detailEl = h("div", { class: "history__detail" },
      h("div", { class: "history__head" },
        h("div", { class: "history__meta" },
          h("span", { class: "code-token" }, `v${ver.rev}`),
          h("span", { class: "t-caption" }, summaryText),
          ver.trigger !== draft.trigger
            ? h("span", { class: "t-caption" }, `Trigger was ${ver.trigger}`)
            : null
        ),
        h("div", { class: "history__actions" },
          modeSwitch,
          h("button", {
            type: "button",
            class: "btn btn--sm",
            onClick: async () => {
              try {
                await navigator.clipboard.writeText(ver.text);
                toast({ message: `Copied v${ver.rev}.` });
              } catch {
                toast({ message: "Couldn't copy version." });
              }
            },
          }, "Copy"),
          h("button", {
            type: "button",
            class: "btn btn--primary btn--sm",
            onClick: () => requestRestore(ver),
          }, `Restore v${ver.rev}`)
        )
      ),
      diffEl
    );

    historyHost.replaceChildren(listEl, detailEl);
    bindScrollCue(listEl);
    bindScrollCue(diffEl);
  }

  function switchTab(nextTab) {
    activeTab = nextTab;
    writeTabBtn.setAttribute("aria-selected", nextTab === "write" ? "true" : "false");
    splitTabBtn.setAttribute("aria-selected", nextTab === "split" ? "true" : "false");
    previewTabBtn.setAttribute("aria-selected", nextTab === "preview" ? "true" : "false");
    historyTabBtn?.setAttribute("aria-selected", nextTab === "history" ? "true" : "false");
    panesHost.classList.toggle("editor__panes--split", nextTab === "split");
    textArea.hidden = nextTab === "preview" || nextTab === "history";
    previewHost.hidden = nextTab === "write" || nextTab === "history";
    historyHost.hidden = nextTab !== "history";
    if (nextTab === "write") {
      previewMoreSlot.hidden = true;
      textArea.focus();
    } else if (nextTab === "history") {
      previewMoreSlot.hidden = true;
      syncTextFromInput();
      renderHistory();
      loadHistory(false);
    } else {
      syncTextFromInput();
      showFullPreview = false;
      renderPreviewNow();
    }
  }

  function renderPreviewNow() {
    const raw = draft.text;
    if (!raw) {
      previewHost.textContent = "(nothing yet)";
      previewMoreSlot.hidden = true;
      previewMoreSlot.replaceChildren();
      return;
    }
    const isCapped = !showFullPreview && raw.length > FAST_PREVIEW_LIMIT;
    const slice = isCapped ? raw.slice(0, FAST_PREVIEW_LIMIT) : raw;
    const formatted = slice.replace(/ /g, "·").replace(/\t/g, "→   ").replace(/\n/g, "¶\n");
    previewHost.textContent = isCapped
      ? `${formatted}\n\n... (${formatNum(raw.length - FAST_PREVIEW_LIMIT)} more characters)`
      : formatted;

    if (isCapped) {
      previewMoreSlot.hidden = false;
      previewMoreSlot.replaceChildren(
        h("button", {
          type: "button",
          class: "btn btn--sm",
          onClick: () => {
            showFullPreview = true;
            renderPreviewNow();
          },
        }, `Show all ${formatNum(raw.length)} characters`)
      );
    } else {
      previewMoreSlot.hidden = true;
      previewMoreSlot.replaceChildren();
    }
    requestAnimationFrame(syncPreviewCue);
  }

  function setFieldError(id, msg) {
    const input = id === "trigger" ? triggerInput : textArea;
    const slot = id === "trigger" ? triggerErrSlot : textErrSlot;
    if (msg) {
      input.setAttribute("aria-invalid", "true");
      input.setAttribute("aria-describedby", `${id}-help ${id}-err`);
      slot.replaceChildren(h("p", { class: "field__error", id: `${id}-err`, role: "alert" }, useIcon("alert"), h("span", null, msg)));
    } else {
      input.removeAttribute("aria-invalid");
      input.setAttribute("aria-describedby", `${id}-help`);
      slot.replaceChildren();
    }
  }

  function triggerError() {
    const v = normalizeTrigger(draft.trigger);
    if (v === "@") return "Trigger is required.";
    if (!TRIGGER_RE.test(v)) return "Use lowercase letters, numbers, - and _, up to 31 characters after @.";
    const dupe = state.commands.find((c) => c.trigger.toLowerCase() === v.toLowerCase() && c.id !== existing?.id);
    if (dupe) return `${v} is already used by "${truncate(dupe.text, 40)}". Pick a different trigger.`;
    return null;
  }

  function textError() {
    const len = textArea.value.length;
    if (!len) return "Text is required.";
    if (len > MAX_TEXT) return `Text is over the ${MAX_TEXT} character limit.`;
    return null;
  }

  function onDelete() {
    if (!existing) return;
    confirmDialog({
      title: `Delete ${existing.trigger}?`,
      body: "It will stop expanding immediately. You can undo this for a few seconds afterwards.",
      confirmLabel: "Delete command",
      danger: true,
      onConfirm: async () => {
        try {
          await request(`/api/commands/${encodeURIComponent(existing.id)}`, { method: "DELETE" });
          const snapshot = existing;
          set("ui", { ...state.ui, dirty: false });
          set("commands", state.commands.filter((c) => c.id !== existing.id));
          emit("commands:changed");
          toast({
            message: `Deleted ${snapshot.trigger}`,
            actionLabel: "Undo",
            onAction: async () => {
              try {
                const restored = await request("/api/commands", {
                  method: "POST",
                  body: {
                    trigger: snapshot.trigger,
                    text: snapshot.text,
                    enabled: snapshot.enabled,
                    ...(snapshot.group ? { group: snapshot.group } : {}),
                  },
                });
                if (restored && !state.commands.some((x) => x.id === restored.id)) {
                  set("commands", [...state.commands, restored]);
                }
                emit("commands:reload");
                emit("commands:changed");
              } catch {}
            },
          });
          announce(`Deleted ${snapshot.trigger}`);
          navigate("/");
        } catch {
          toast({ message: "Couldn't delete command." });
        }
      },
    });
  }

  async function onSubmit(e) {
    e.preventDefault();
    syncTextFromInput();
    const tErr = triggerError();
    const xErr = textError();
    setFieldError("trigger", tErr);
    setFieldError("text", xErr);
    if (tErr || xErr) {
      if (xErr && (activeTab === "preview" || activeTab === "history")) switchTab("write");
      focusFirstInvalid(container);
      return;
    }
    submitBtn.disabled = true;
    const original = submitBtn.textContent;
    submitBtn.textContent = "Saving...";
    try {
      const trimmedGroup = draft.group.trim();
      const body = {
        trigger: normalizeTrigger(draft.trigger),
        text: draft.text,
        enabled: draft.enabled,
        ...(isNew ? (trimmedGroup ? { group: trimmedGroup } : {}) : { group: trimmedGroup }),
      };
      let saved = null;
      const makeSummary = (item) => ({
        id: item.id,
        trigger: item.trigger,
        enabled: item.enabled,
        ...(item.group ? { group: item.group } : {}),
        preview: truncate(item.text || "", 72),
        lines: item.text ? item.text.split("\n").length : 0,
        words: item.text && item.text.trim() ? item.text.trim().split(/\s+/).length : 0,
        chars: (item.text || "").length,
        createdAt: item.createdAt,
        updatedAt: item.updatedAt,
      });
      if (isNew) {
        saved = await request("/api/commands", { method: "POST", body });
        if (saved && !state.commands.some((c) => c.id === saved.id)) {
          commandBodyCache.set(saved.id, saved.text || "");
          set("commands", [...state.commands, makeSummary(saved)]);
          set("ui", { ...state.ui, selectedId: saved.id, dirty: false });
        }
      } else {
        saved = await request(`/api/commands/${encodeURIComponent(existing.id)}`, { method: "PATCH", body });
        if (saved) {
          commandBodyCache.set(saved.id, saved.text || "");
          const summary = makeSummary(saved);
          set("commands", state.commands.map((c) => c.id === existing.id ? summary : c));
          set("ui", { ...state.ui, selectedId: saved.id, dirty: false });
        }
      }
      emit("commands:changed");
      toast({ message: isNew ? `Created ${body.trigger}` : `Saved ${body.trigger}` });
      announce(isNew ? "Command created." : "Command saved.");
      navigate("/");
    } catch (err) {
      if (err instanceof ApiError) {
        if (err.code === "E_CONFLICT" && err.field === "trigger") setFieldError("trigger", err.message || "Trigger is already used.");
        else if (err.code === "E_VALIDATION" && err.field === "trigger") setFieldError("trigger", err.message || "Invalid trigger.");
        else if (err.code === "E_VALIDATION" && err.field === "text") setFieldError("text", err.message || "Invalid text.");
        else if (err.code === "E_UNAUTHORIZED") toast({ message: "This browser is no longer paired." });
        else toast({ message: "Couldn't save command." });
        focusFirstInvalid(container);
      } else {
        toast({ message: "Couldn't save command." });
      }
      submitBtn.disabled = false;
      submitBtn.textContent = original;
    }
  }

  return {
    title: isNew ? "Create command" : "Edit command",
    unmount() {
      clearTimeout(metaTimer);
      clearTimeout(previewTimer);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("beforeunload", onBeforeUnload);
      set("ui", { ...state.ui, dirty: false });
    },
  };
}

export default {};