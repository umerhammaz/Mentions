const XLINK = "http://www.w3.org/1999/xlink";

export function h(tag, props, ...children) {
  const el = document.createElement(tag);
  if (props) {
    for (const [k, v] of Object.entries(props)) {
      if (v == null || v === false) continue;
      if (k === "class") el.className = v;
      else if (k === "dataset") { for (const [dk, dv] of Object.entries(v)) if (dv != null) el.dataset[dk] = dv; }
      else if (k.startsWith("on") && typeof v === "function") el.addEventListener(k.slice(2).toLowerCase(), v);
      else if (k === "style" && typeof v === "object") Object.assign(el.style, v);
      else if (k === "text") el.textContent = v;
      else if (k === "value" && k in el) { el.value = v; el.setAttribute(k, v); }
      else if (k === "html") { /* banned */ }
      else el.setAttribute(k, v === true ? "" : v);
    }
  }
  for (const c of children.flat()) {
    if (c == null || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

export function frag(...children) {
  const f = document.createDocumentFragment();
  for (const c of children.flat()) if (c != null && c !== false) f.append(c instanceof Node ? c : document.createTextNode(String(c)));
  return f;
}

export function on(root, type, selector, fn) {
  const handler = (e) => {
    const t = e.target.closest(selector);
    if (t && root.contains(t)) fn(e, t);
  };
  root.addEventListener(type, handler);
  return () => root.removeEventListener(type, handler);
}

export function patchList(parent, items, { key, create, update }) {
  const existing = new Map();
  for (const child of Array.from(parent.children)) {
    const k = child.dataset.key;
    if (k) existing.set(k, child);
    else child.remove();
  }
  const seen = new Set();
  for (const item of items) {
    const k = String(key(item));
    seen.add(k);
    const el = existing.get(k);
    if (el) update(el, item);
    else parent.append(create(item));
  }
  for (const [k, el] of existing) if (!seen.has(k)) el.remove();
}

const PHOSPHOR_CDN = "https://cdn.jsdelivr.net/npm/@phosphor-icons/core@2.1.1/assets/regular";
const PHOSPHOR_MAP = {
  list: "list",
  sliders: "sliders",
  plus: "plus",
  more: "dots-three",
  check: "check",
  pause: "pause",
  play: "play",
  alert: "warning",
  info: "info",
  x: "x",
  copy: "copy",
  "chevron-down": "caret-down",
  "sort-asc": "sort-ascending",
  "sort-desc": "sort-descending",
  "status-ok": "check-circle",
  "status-warn": "warning-circle",
  "status-pause": "pause-circle",
  "status-wait": "circle-dashed",
};

export function useIcon(id, size = "") {
  const name = PHOSPHOR_MAP[id] || id;
  const el = document.createElement("span");
  el.className = size ? `icon icon--${size} icon--ph` : "icon icon--ph";
  el.setAttribute("aria-hidden", "true");
  el.style.setProperty("--ph-src", `url("${PHOSPHOR_CDN}/${name}.svg")`);
  return el;
}

export function bindScrollCue(el) {
  if (!el) return () => {};
  el.classList.add("scroll-cue");
  let glided = false;
  const sync = () => {
    const overflow = el.scrollHeight > el.clientHeight + 1;
    if (!overflow) {
      el.removeAttribute("data-scroll-top");
      el.removeAttribute("data-scroll-bottom");
      return;
    }
    if (!glided) {
      glided = true;
      el.classList.add("scroll-cue--glide");
      el.addEventListener("animationend", () => el.classList.remove("scroll-cue--glide"), { once: true });
    }
    if (el.scrollTop <= 1) el.removeAttribute("data-scroll-top");
    else el.setAttribute("data-scroll-top", "true");
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 1) el.removeAttribute("data-scroll-bottom");
    else el.setAttribute("data-scroll-bottom", "true");
  };
  el.addEventListener("scroll", sync, { passive: true });
  requestAnimationFrame(sync);
  return sync;
}