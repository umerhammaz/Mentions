import { h, useIcon } from "./dom.js";
import { formatDate, formatNum, truncate } from "./a11y.js";

export function renderChip(health) {
  const host = document.getElementById("status");
  if (!host) return;
  host.replaceChildren(chipFor(health));
}

function chipFor(hState) {
  const s = hState?.state || "unknown";
  const labelMap = {
    unknown: "Checking...",
    connecting: "Checking...",
    online: "Active",
    paused: "Paused",
    demo: "Browser mode",
    offline: "Offline",
    unpaired: "Not paired",
    "version-mismatch": "Update needed",
  };
  const toneMap = {
    online: "success",
    paused: "warning",
    demo: "info",
    offline: "danger",
    unpaired: "warning",
    "version-mismatch": "danger",
    unknown: "neutral",
    connecting: "neutral",
  };
  const iconMap = {
    online: "status-ok",
    paused: "status-pause",
    demo: "info",
    offline: "status-warn",
    unpaired: "status-warn",
    "version-mismatch": "status-warn",
    unknown: "status-wait",
    connecting: "status-wait",
  };
  const tone = toneMap[s] || "neutral";
  return h("span", { class: `chip chip--${tone}`, role: "status" },
    useIcon(iconMap[s] || "status-wait", "sm"),
    h("span", null, labelMap[s] || s)
  );
}

export function renderBanner({ tone = "info", title, body, actions = [] }) {
  const banners = document.getElementById("banners");
  if (!banners) return null;
  const el = h("div", { class: `banner banner--${tone}`, role: tone === "danger" ? "alert" : "status" },
    useIcon(tone === "danger" ? "alert" : tone === "warning" ? "alert" : "info"),
    h("div", { class: "banner__body" },
      title ? h("div", { class: "banner__title" }, title) : null,
      body ? h("div", null, body) : null
    ),
    actions.length ? h("div", { class: "banner__actions" }, ...actions) : null
  );
  banners.append(el);
  return el;
}

export function clearBanners() {
  const banners = document.getElementById("banners");
  if (banners) banners.replaceChildren();
}

export function field({ id, label, help, control, error, required = false, optional = false }) {
  const target = control?.matches?.("input, textarea, select")
    ? control
    : control?.querySelector?.("input, textarea, select") || control;
  const describedby = [help && `${id}-help`, error && `${id}-err`].filter(Boolean).join(" ") || null;
  if (target && describedby) target.setAttribute("aria-describedby", describedby);
  if (target && required) target.setAttribute("required", "");
  if (target && error) target.setAttribute("aria-invalid", "true");
  return h("div", { class: "field" },
    h("label", { class: "field__label", for: id },
      label,
      required ? h("span", { class: "t-caption", style: { fontWeight: "400" } }, " · required") :
      optional ? h("span", { class: "t-caption", style: { fontWeight: "400" } }, " · optional") : null
    ),
    control,
    help ? h("p", { class: "field__help", id: `${id}-help` }, help) : null,
    error ? h("p", { class: "field__error", id: `${id}-err`, role: "alert" }, useIcon("alert"), h("span", null, error)) : null
  );
}

export function primaryButton(label, onClick, opts = {}) {
  return h("button", { class: `btn ${opts.variant ? `btn--${opts.variant}` : "btn--primary"}`, type: opts.type || "button", onClick }, label);
}

export function iconButton(iconId, label, onClick) {
  return h("button", { class: "icon-btn", type: "button", "aria-label": label, title: label, onClick }, useIcon(iconId));
}

export function overflowMenu(items) {
  return h("div", { style: { position: "relative", display: "inline-block" }, onClick: (e) => e.stopPropagation() }, (() => {
    const trigger = h("button", {
      class: "icon-btn",
      type: "button",
      "aria-haspopup": "menu",
      "aria-expanded": "false",
      "aria-label": "More actions",
      title: "More actions",
    }, useIcon("more"));
    let menu = null;
    function close() {
      if (menu) {
        menu.remove();
        menu = null;
        trigger.setAttribute("aria-expanded", "false");
        document.removeEventListener("pointerdown", onDoc);
        window.removeEventListener("scroll", close, true);
        window.removeEventListener("resize", close);
      }
    }
    function onDoc(e) {
      if (!menu?.contains(e.target) && !trigger.contains(e.target)) close();
    }
    trigger.addEventListener("click", (e) => {
      e.stopPropagation();
      if (menu) return close();
      menu = h("div", { class: "menu", role: "menu", onClick: (ev) => ev.stopPropagation() },
        ...items.map((it) => h("button", {
          type: "button",
          role: "menuitem",
          disabled: it.disabled ? true : null,
          "aria-disabled": it.disabled ? "true" : null,
          "data-danger": it.danger ? "true" : null,
          onClick: (ev) => {
            ev.stopPropagation();
            if (it.disabled) return;
            close();
            it.onSelect();
          },
        }, it.label))
      );
      const rect = trigger.getBoundingClientRect();
      menu.style.position = "fixed";
      menu.style.insetInlineEnd = "auto";
      menu.style.right = `${Math.max(8, window.innerWidth - rect.right)}px`;
      menu.style.top = `${rect.bottom + 4}px`;
      document.body.append(menu);
      const mRect = menu.getBoundingClientRect();
      if (mRect.bottom > window.innerHeight - 8 && rect.top - mRect.height - 4 >= 8) {
        menu.style.top = `${rect.top - mRect.height - 4}px`;
      }
      trigger.setAttribute("aria-expanded", "true");
      const enabledBtns = () => Array.from(menu.querySelectorAll("button:not(:disabled)"));
      enabledBtns()[0]?.focus();
      setTimeout(() => {
        document.addEventListener("pointerdown", onDoc);
        window.addEventListener("scroll", close, true);
        window.addEventListener("resize", close);
      }, 0);
      menu.addEventListener("keydown", (ev) => {
        if (ev.key === "Escape") {
          ev.preventDefault();
          close();
          trigger.focus();
          return;
        }
        const list = enabledBtns();
        if (!list.length) return;
        const idx = list.indexOf(document.activeElement);
        if (ev.key === "ArrowDown") {
          ev.preventDefault();
          list[(idx + 1) % list.length].focus();
        } else if (ev.key === "ArrowUp") {
          ev.preventDefault();
          list[(idx - 1 + list.length) % list.length].focus();
        }
      });
    });
    return trigger;
  })());
}

export function confirmDialog({ title, body, confirmLabel = "Confirm", danger = false, onConfirm }) {
  const dlg = document.getElementById("confirm");
  if (!dlg) return;
  dlg.replaceChildren(
    h("h2", { class: "dialog__title t-headline" }, title),
    h("p", { class: "dialog__body t-body" }, body),
    h("div", { class: "dialog__actions" },
      h("button", { class: "btn btn--quiet", type: "button", onClick: () => dlg.close("cancel") }, "Cancel"),
      h("button", { class: `btn ${danger ? "btn--danger" : "btn--primary"}`, type: "button", onClick: () => dlg.close("confirm") }, confirmLabel)
    )
  );
  dlg.returnValue = "";
  if (!dlg.open) dlg.showModal();
  const onBackdrop = (e) => {
    if (e.target === dlg) dlg.close("cancel");
  };
  dlg.addEventListener("click", onBackdrop);
  dlg.addEventListener("close", function onClose() {
    dlg.removeEventListener("close", onClose);
    dlg.removeEventListener("click", onBackdrop);
    if (dlg.returnValue === "confirm") onConfirm?.();
  }, { once: true });
}

export function toast({ message, actionLabel, onAction, duration = 6000 }) {
  const host = document.getElementById("toast-host");
  if (!host) return;
  const el = h("div", { class: "toast", role: "status" },
    h("span", { style: { flex: "1" } }, message),
    actionLabel ? h("button", { type: "button", onClick: () => { el.remove(); onAction?.(); } }, actionLabel) : null,
    h("button", { type: "button", "aria-label": "Dismiss", onClick: () => el.remove() }, useIcon("x"))
  );
  host.append(el);
  if (duration) setTimeout(() => el.remove(), duration);
}

export function emptyState({ title, body, example, primaryLabel, primaryHref, secondary }) {
  return h("div", { class: "empty" },
    h("h2", { class: "t-title" }, title),
    h("p", { class: "t-body" }, body),
    example ? h("div", { class: "empty__example" }, ...example) : null,
    h("div", { class: "empty__actions" },
      primaryHref ? h("a", { class: "btn btn--primary", href: primaryHref }, primaryLabel) : null,
      secondary || null
    )
  );
}

export { formatDate, formatNum, truncate };