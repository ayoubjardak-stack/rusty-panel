// Rusty Panel web app: a small single-page app with no build step.
"use strict";

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const enc = encodeURIComponent;

const state = { me: null, servers: [], timers: [], ws: null, look: { panel_name: "Rusty Panel", theme: "dark", accent: "#e8743b" } };

// ---------- look (theme, accent, name) ----------
function lighten(hex, amt = 0.18) {
  const n = parseInt(hex.slice(1), 16);
  const ch = (v) => Math.round(v + (255 - v) * amt);
  const r = ch(n >> 16), g = ch((n >> 8) & 255), b = ch(n & 255);
  return "#" + ((1 << 24) | (r << 16) | (g << 8) | b).toString(16).slice(1);
}
function applyLook(look) {
  state.look = { ...state.look, ...look };
  const root = document.documentElement, light = state.look.theme === "light";
  root.dataset.theme = light ? "light" : "dark";
  const a = state.look.accent;
  if (/^#[0-9a-f]{6}$/i.test(a)) {
    // Any colour can be picked, so the words on it and the links in it are kept readable.
    const contrast = (x, y) => (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
    const bright = lum(a) > 0.36;
    let fill = a, ink = a;
    if (!bright) for (let i = 0; i < 12 && contrast(lum(fill), 1) < 3.4; i++) fill = darken(fill, 0.04);
    const ground = light ? 1 : 0.012;
    for (let i = 0; i < 24 && contrast(lum(ink), ground) < 5; i++) ink = light ? darken(ink, 0.06) : lighten(ink, 0.08);
    root.style.setProperty("--accent", a);
    root.style.setProperty("--accent-2", ink);
    root.style.setProperty("--accent-fill", fill);
    root.style.setProperty("--on-accent", bright ? "#1a1206" : "#fff");
  }
  document.title = state.look.panel_name;
}
function brandHtml() {
  const n = state.look.panel_name || "Rusty Panel";
  const parts = n.split(" ");
  const last = parts.length > 1 ? parts.pop() : "";
  return `<img src="/rusty-panel-icon.svg?v=2" alt=""><span>${esc(parts.join(" "))}${last ? ` <b>${esc(last)}</b>` : ""}</span>`;
}
async function loadLook() { try { applyLook(await api("GET", "/appearance", undefined, { quiet401: true })); } catch {} }

// ---------- helpers ----------
async function api(method, path, body, opts = {}) {
  const init = { method, credentials: "same-origin", headers: {} };
  if (body instanceof FormData) init.body = body;
  else if (body !== undefined) { init.body = JSON.stringify(body); init.headers["Content-Type"] = "application/json"; }
  const res = await fetch("/api" + path, init);
  if (res.status === 401 && !opts.quiet401) { state.me = null; if (!location.hash.startsWith("#/login")) location.hash = "#/login"; throw new Error("Please sign in"); }
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = text; }
  if (!res.ok) throw new Error((data && data.error) || res.statusText || "Request failed");
  return data;
}

function toast(msg, error = false) {
  const t = document.createElement("div");
  t.className = "toast" + (error ? " error" : "");
  t.setAttribute("role", error ? "alert" : "status");
  t.innerHTML = icon(error ? "warn" : "check");
  t.append(Object.assign(document.createElement("span"), { textContent: msg }));
  $("#toasts").appendChild(t);
  setTimeout(() => t.remove(), error ? 6000 : 3500);
}

async function run(fn, okMsg) {
  try { const r = await fn(); if (okMsg) toast(okMsg); return r; }
  catch (e) { toast(e.message, true); return undefined; }
}

function fmtBytes(b) {
  if (!b) return "0 B";
  const u = ["B", "KB", "MB", "GB", "TB"]; let i = 0;
  while (b >= 1024 && i < u.length - 1) { b /= 1024; i++; }
  return (i ? b.toFixed(1) : b) + " " + u[i];
}
const fmtDate = (s) => (s ? new Date(s * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" }) : "");
const fmtDay = (s) => (s ? new Date(s * 1000).toLocaleDateString([], { dateStyle: "medium" }) : "");
function fmtUptime(start) {
  if (!start) return "-";
  let s = Math.max(0, Math.floor(Date.now() / 1000 - start));
  const d = Math.floor(s / 86400); s %= 86400;
  const h = Math.floor(s / 3600); s %= 3600;
  const m = Math.floor(s / 60);
  return (d ? d + "d " : "") + (h ? h + "h " : "") + m + "m";
}
const isAdmin = () => state.me && state.me.role === "admin";
const verLabel = (s) => (s.flavor === "custom" ? "custom jar" : `${s.flavor} ${s.version}`);
function syncNavDot(s) { const d = $(`.nav a[href="#/server/${s.id}"] .dot`); if (d) d.className = "dot " + s.status; }
const badge = (status, word = STATUS_WORD[status] || status) => `<span class="badge st ${esc(status)}">${esc(word)}</span>`;

function every(ms, fn) { const id = setInterval(fn, ms); state.timers.push(id); }
function clearPage() {
  closeModal();
  navOpen(false);
  state.timers.forEach(clearInterval); state.timers = [];
  if (state.ws) { state.ws.onclose = null; state.ws.close(); state.ws = null; }
}

function modal(html, { wide = false } = {}) {
  const root = $("#modal-root"), before = document.activeElement;
  root.innerHTML = `<div class="modal-back"><div class="modal ${wide ? "wide" : ""}" role="dialog" aria-modal="true" tabindex="-1"><button type="button" class="modal-x" data-close aria-label="Close" title="Close">${icon("x")}</button>${html}</div></div>`;
  const back = $(".modal-back", root), m = $(".modal", root), h = $("h2", m);
  if (h) { h.id = "modal-title"; m.setAttribute("aria-labelledby", "modal-title"); }
  back.addEventListener("mousedown", (e) => { if (e.target === back && !$("textarea.editor", m)) $(".modal-x", m).click(); });
  // Tab goes round inside the window, not through the page behind it.
  m.addEventListener("keydown", (e) => {
    if (e.key !== "Tab" || e.defaultPrevented) return;
    const f = $$("a[href], button, input, select, textarea", m).filter((x) => !x.disabled && x.offsetParent !== null && x.type !== "hidden");
    const first = f[0], last = f[f.length - 1];
    if (e.shiftKey && (document.activeElement === first || document.activeElement === m)) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  });
  $$("[data-close]", root).forEach((b) => b.addEventListener("click", closeModal));
  m.focus({ preventScroll: true });
  state.focusBack = before && before !== document.body ? before : null;
  document.body.classList.add("modal-open");
  return m;
}
function closeModal() {
  if (!$("#modal-root").innerHTML) return;
  $("#modal-root").innerHTML = "";
  document.body.classList.remove("modal-open");
  if (state.focusBack && state.focusBack.isConnected) state.focusBack.focus({ preventScroll: true });
  state.focusBack = null;
}

function confirmBox(title, text, okLabel = "Confirm", danger = true) {
  return new Promise((resolve) => {
    const m = modal(`<h2>${esc(title)}</h2><p class="muted">${esc(text)}</p>
      <div class="modal-foot"><button data-close>Cancel</button><button class="${danger ? "btn-red" : "btn-primary"}" id="ok">${esc(okLabel)}</button></div>`);
    $("#ok", m).onclick = () => { closeModal(); resolve(true); };
    $$("[data-close]", m).forEach((b) => b.addEventListener("click", () => resolve(false)));
  });
}

function promptBox(title, label, value = "") {
  return new Promise((resolve) => {
    const m = modal(`<h2>${esc(title)}</h2><form><label><span>${esc(label)}</span><input id="pv" value="${esc(value)}" required></label>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">OK</button></div></form>`);
    const input = $("#pv", m); input.focus(); input.select();
    $("form", m).onsubmit = (e) => { e.preventDefault(); const v = input.value; closeModal(); resolve(v); };
    $$("[data-close]", m).forEach((b) => b.addEventListener("click", () => resolve(null)));
  });
}

// ---------- icons ----------
// Line icons, drawn on a 24 by 24 grid, so they look the same on every computer and phone.
const ICONS = {
  grid: `<rect x="3.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.5"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.5"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.5"/>`,
  users: `<circle cx="9" cy="8" r="3.5"/><path d="M2.5 20c.4-3.6 3-5.5 6.500-5.500s6.100 1.900 6.500 5.500"/><path d="M15.500 4.800a3.500 3.500 0 0 1 0 6.400M18 15c2 .700 3.200 2.400 3.500 5"/>`,
  user: `<circle cx="12" cy="8" r="4"/><path d="M4.500 20.500c.5-4 3.500-6 7.500-6s7 2 7.500 6"/>`,
  sliders: `<path d="M4 7h9M17 7h3M4 17h3M11 17h9"/><circle cx="15" cy="7" r="2"/><circle cx="9" cy="17" r="2"/>`,
  puzzle: `<path d="M4 8h4.200a2.300 2.300 0 1 1 4.600 0H17v4.200a2.300 2.300 0 1 1 0 4.600V21H4v-4.500a2.200 2.200 0 1 0 0-4.300z"/>`,
  log: `<path d="M6 3.500h9l4 4V20.500H6z"/><path d="M9.500 11h6M9.500 14.500h6M9.500 7.500h3"/>`,
  plus: `<path d="M12 5v14M5 12h14"/>`,
  import: `<path d="M12 3.500v11M7.500 10.500l4.500 4.500 4.500-4.500M4 16.500v4h16v-4"/>`,
  upload: `<path d="M12 15.500v-11M7.500 8.500L12 4l4.500 4.500M4 16.500v4h16v-4"/>`,
  network: `<rect x="9" y="3.500" width="6" height="5" rx="1"/><rect x="3" y="15.500" width="6" height="5" rx="1"/><rect x="15" y="15.500" width="6" height="5" rx="1"/><path d="M12 8.500V12M6 15.500V12h12v3.500"/>`,
  book: `<path d="M12 6.500C10 5 7 4.500 3.500 4.500v14c3.500 0 6.500.500 8.500 2 2-1.500 5-2 8.500-2v-14c-3.500 0-6.500.500-8.500 2zM12 6.500v14"/>`,
  terminal: `<rect x="3" y="4.500" width="18" height="15" rx="2"/><path d="M7 9.500l3 2.500-3 2.500M12.500 15H17"/>`,
  clock: `<circle cx="12" cy="12" r="8.500"/><path d="M12 7.500V12l3 2"/>`,
  archive: `<rect x="3" y="4.500" width="18" height="4.500" rx="1"/><path d="M5 9v10.500h14V9M10 13h4"/>`,
  folder: `<path d="M3.500 6.500a1 1 0 0 1 1-1H9l2 2.500h8.500a1 1 0 0 1 1 1v9.500a1 1 0 0 1-1 1h-15a1 1 0 0 1-1-1z"/>`,
  file: `<path d="M6 3.500h8l4.500 4.500v12.500H6z"/><path d="M14 3.500V8h4.500"/>`,
  code: `<path d="M8.500 8L4.500 12l4 4M15.500 8l4 4-4 4M13.500 5.500l-3 13"/>`,
  chart: `<path d="M4 4v16h16"/><path d="M7.500 15l3.500-4.500 3 2.500 5-6.500"/>`,
  store: `<path d="M5 9v11h14V9M3.500 9L5.500 4h13l2 5c0 1.500-1.300 2.500-2.800 2.500S15 10.500 15 9c0 1.500-1.300 2.500-3 2.500S9 10.500 9 9c0 1.500-1.300 2.500-2.700 2.500S3.500 10.500 3.500 9zM10 20v-4.500h4V20"/>`,
  chat: `<path d="M4 5.500h16v11h-9L6.500 20v-3.500H4z"/><path d="M8.500 11h.010M12 11h.010M15.500 11h.010" stroke-width="2.400"/>`,
  update: `<path d="M20 11.500a8 8 0 0 0-14-5L4 8.500M4 4v4.500h4.500M4 12.500a8 8 0 0 0 14 5l2-2M20 20v-4.500h-4.500"/>`,
  braces: `<path d="M9 4.500c-2 0-3 .800-3 2.700v2.300c0 1.500-.700 2.500-2.500 2.500C5.300 12 6 13 6 14.500v2.300c0 1.900 1 2.700 3 2.700M15 4.500c2 0 3 .800 3 2.700v2.300c0 1.500.700 2.500 2.500 2.500-1.800 0-2.500 1-2.500 2.500v2.300c0 1.900-1 2.700-3 2.700"/>`,
  wrench: `<path d="M14.500 6.500a4.500 4.500 0 0 1 5.800-1.200l-3 3 .700 2 2 .700 1.200-1.200c.100 3.300-3 5.800-6.200 4.700L8 21.500 3.500 17l7-7c-.500-1.500 1-4 4-3.500z"/>`,
  play: `<path d="M7 4.500v15l12-7.500z" fill="currentColor"/>`,
  stop: `<rect x="6" y="6" width="12" height="12" rx="1.500" fill="currentColor"/>`,
  restart: `<path d="M19.500 12a7.500 7.500 0 1 1-2.300-5.400L19.500 9M19.500 4v5h-5"/>`,
  x: `<path d="M6 6l12 12M18 6L6 18"/>`,
  copy: `<rect x="8.500" y="8.500" width="12" height="12" rx="2"/><path d="M15.500 8.500v-3a2 2 0 0 0-2-2h-8a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h3"/>`,
  dots: `<path d="M5.500 12h.010M12 12h.010M18.500 12h.010" stroke-width="3.200"/>`,
  menu: `<path d="M4 7h16M4 12h16M4 17h16"/>`,
  logout: `<path d="M10 4H5v16h5M14.500 8l4 4-4 4M9.500 12h9"/>`,
  cpu: `<rect x="6.500" y="6.500" width="11" height="11" rx="1.500"/><path d="M10 10h4v4h-4zM9.500 3v3.500M14.500 3v3.500M9.500 17.500V21M14.500 17.500V21M3 9.500h3.500M3 14.500h3.500M17.500 9.500H21M17.500 14.500H21"/>`,
  memory: `<rect x="2.500" y="7" width="19" height="9" rx="1.500"/><path d="M6.500 10v3M10.200 10v3M13.800 10v3M17.500 10v3M5.500 16v2.500M9.800 16v2.500M14.200 16v2.500M18.500 16v2.500"/>`,
  server: `<rect x="3.500" y="4" width="17" height="6.500" rx="1.500"/><rect x="3.500" y="13.500" width="17" height="6.500" rx="1.500"/><path d="M7 7.250h.010M7 16.750h.010" stroke-width="2.400"/><path d="M11 7.250h6M11 16.750h6"/>`,
  cube: `<path d="M12 3l8 4.500v9L12 21l-8-4.500v-9z"/><path d="M4 7.500l8 4.500 8-4.500M12 12v9"/>`,
  bot: `<rect x="4.500" y="8" width="15" height="11" rx="2.500"/><path d="M12 8V4.500M9 19v1.500M15 19v1.500M2.500 12v3M21.500 12v3"/><path d="M9 13h.010M15 13h.010" stroke-width="2.800"/>`,
  search: `<circle cx="11" cy="11" r="6.500"/><path d="M16 16l4.500 4.500"/>`,
  edit: `<path d="M4 20l1-4.500L16.500 4 20 7.500 8.500 19z"/><path d="M14 6.500L17.500 10"/>`,
  trash: `<path d="M4 6.500h16M9 6.500V4h6v2.500M6 6.500l1 14h10l1-14M10 10.500v6M14 10.500v6"/>`,
  info: `<circle cx="12" cy="12" r="8.500"/><path d="M12 11v5"/><path d="M12 8h.010" stroke-width="2.400"/>`,
  warn: `<path d="M12 4l9 16H3z"/><path d="M12 10v4.500"/><path d="M12 17.200h.010" stroke-width="2.400"/>`,
  check: `<path d="M5 12.500l4.500 4.500L19 7.500"/>`,
  up: `<path d="M12 19V5M6 11l6-6 6 6"/>`,
  down: `<path d="M12 5v14M6 13l6 6 6-6"/>`,
  chevron: `<path d="M7 10l5 5 5-5"/>`,
  eye: `<path d="M2.500 12C5 7.500 8.300 5.500 12 5.500s7 2 9.500 6.500c-2.500 4.500-5.800 6.500-9.500 6.500S5 16.500 2.500 12z"/><circle cx="12" cy="12" r="2.800"/>`,
  external: `<path d="M13.500 4H20v6.500M20 4l-9 9M17 14v6H4V7h6"/>`,
  lock: `<rect x="5" y="10.500" width="14" height="10" rx="2"/><path d="M8 10.500V8a4 4 0 0 1 8 0v2.500"/>`,
  key: `<circle cx="8" cy="15" r="4.500"/><path d="M11.500 11.500L20 3.500M16 7.500l3 3"/>`,
  palette: `<path d="M12 3.500a8.500 8.500 0 1 0 0 17c1.500 0 2-1 1.700-2.100-.400-1.500.500-2.400 1.900-2.400h2c1.800 0 2.900-1.200 2.900-3.200 0-5-3.700-9.300-8.500-9.300z"/><path d="M8 11.500h.010M10.500 7.800h.010M15 8.300h.010" stroke-width="2.600"/>`,
  bell: `<path d="M6 16.500V11a6 6 0 0 1 12 0v5.500l1.500 1.500h-15zM10 20.500h4"/>`,
  globe: `<circle cx="12" cy="12" r="8.500"/><path d="M3.500 12h17M12 3.500c5 5.300 5 11.700 0 17-5-5.300-5-11.700 0-17z"/>`,
  join: `<rect x="2.500" y="7" width="19" height="11" rx="4"/><path d="M7.500 10.500v4M5.500 12.500h4"/><path d="M15 13.800h.010M17.800 11.200h.010" stroke-width="2.600"/>`,
};
const icon = (name, cls = "") => `<svg class="ic ${cls}" viewBox="0 0 24 24" aria-hidden="true">${ICONS[name] || ICONS.cube}</svg>`;

// ---------- small pieces of the page ----------
const STATUS_WORD = { running: "Online", starting: "Starting", stopping: "Stopping", installing: "Installing", stopped: "Offline" };
const statusWord = (s) => (s.edition === "bot" && s.status === "installing" ? "Being set up" : STATUS_WORD[s.status] || s.status);
const isProxy = (s) => ["waterdogpe", "velocity"].includes(s.flavor);
// The coloured tile in front of a server or bot.
const kindTile = (s, cls = "") => { const k = s.edition === "bot" ? "bot" : isProxy(s) ? "proxy" : s.edition; return `<span class="tile tile-${esc(k)} ${cls}">${icon({ bot: "bot", proxy: "network", bedrock: "cube" }[k] || "cube")}</span>`; };
const EDITION_WORD = { java: "Java", bedrock: "Bedrock", bot: "Bot" };
// "Java · Paper 26.3.1", or only the type when its name already says the edition.
const kindLine = (s) => `${new RegExp(EDITION_WORD[s.edition] || "^$").test(s.flavor_label) ? "" : (EDITION_WORD[s.edition] || esc(s.edition)) + " &middot; "}${esc(s.flavor_label)}${s.flavor === "custom" ? "" : " " + esc(s.version)}`;
const pageHead = (title, sub, actions = "") => `<div class="page-head"><div><h1>${esc(title)}</h1>${sub ? `<p class="muted">${sub}</p>` : ""}</div>${actions ? `<div class="row">${actions}</div>` : ""}</div>`;
const emptyBox = (ic, title, text = "", action = "") => `<div class="empty">${icon(ic)}<b>${title}</b>${text ? `<p>${text}</p>` : ""}${action}</div>`;
const meter = (pct) => `<div class="bar ${pct >= 90 ? "hot" : ""}"><div style="width:${Math.max(0, Math.min(100, pct || 0))}%"></div></div>`;
const loading = `<div class="loading"><div class="spinner"></div></div>`;
new MutationObserver(labelCells).observe(document.documentElement, { childList: true, subtree: true });
// Menus close when you click somewhere else, pick something or press Escape. Copy buttons work everywhere.
document.addEventListener("click", (e) => {
  const m = e.target.closest("details.menu");
  $$("details.menu[open]").forEach((d) => { if (d !== m || e.target.closest(".menu-pop a, .menu-pop button")) d.open = false; });
  const c = e.target.closest("[data-copy]");
  if (c) { e.preventDefault(); copyText(c.dataset.copy, "Copied " + c.dataset.copy); }
});
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  const open = $$("details.menu[open]");
  if (open.length) { open.forEach((d) => { d.open = false; $("summary", d).focus(); }); return; }
  if (document.body.classList.contains("nav-open")) { navOpen(false); return; }
  // A window with a file in it stays, so Escape can't throw away what you typed.
  const b = $("#modal-root .modal");
  if (b && !$("textarea.editor", b)) { const c = $("[data-close]", b); c ? c.click() : closeModal(); }
});
// A tab stop can't be a label in Safari and Firefox, so "Upload" buttons answer to Enter and Space here.
document.addEventListener("keydown", (e) => {
  const l = e.target.matches && e.target.matches("label.btn[tabindex]") ? e.target : null;
  if (l && (e.key === "Enter" || e.key === " ")) { e.preventDefault(); l.click(); }
});
// Changes an element only when its content is different, so nothing blinks while the page refreshes itself.
function paint(el, html) {
  if (!el || el._html === html) return false;
  el._html = html; el.innerHTML = html; return true;
}
// navigator.clipboard isn't there on plain http, so there's an older way behind it.
async function copyText(text, what = "Copied") {
  try { await navigator.clipboard.writeText(text); }
  catch {
    const t = document.createElement("textarea"); t.value = text; t.style.cssText = "position:fixed;opacity:0"; document.body.appendChild(t); t.select();
    const ok = document.execCommand("copy"); t.remove();
    if (!ok) return toast("Couldn't copy it. Select the text and copy it yourself.", true);
  }
  toast(what);
}
// On a phone each table row becomes a block, and every value shows the name of its column.
function labelCells() {
  for (const t of $$("table")) {
    if (!t.tHead) continue;
    t.classList.add("stack");
    const names = [...t.tHead.rows[0].cells].map((c) => c.textContent);
    for (const r of t.tBodies[0].rows) if (r.cells.length === names.length) [...r.cells].forEach((c, i) => { if (c.dataset.l === undefined) c.dataset.l = names[i]; });
  }
}
function navOpen(on) {
  document.body.classList.toggle("nav-open", on);
  const b = $("#nav-toggle"); if (b) b.setAttribute("aria-expanded", String(on));
  if (on) $(".sidebar a")?.focus();
}
function busy(on) { $("#busy").classList.toggle("on", on); }
function lum(hex) {
  const n = parseInt(hex.slice(1), 16);
  const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
  return 0.2126 * f(n >> 16) + 0.7152 * f((n >> 8) & 255) + 0.0722 * f(n & 255);
}
function darken(hex, amt) {
  const n = parseInt(hex.slice(1), 16), ch = (v) => Math.round(v * (1 - amt));
  return "#" + ((1 << 24) | (ch(n >> 16) << 16) | (ch((n >> 8) & 255) << 8) | ch(n & 255)).toString(16).slice(1);
}
// The eye that shows what's in a password box.
function passwordEye(root) {
  $$("input[type=password]", root).forEach((i) => {
    const b = document.createElement("button"); b.type = "button"; b.className = "pw-eye"; b.innerHTML = icon("eye"); b.title = "Show the password"; b.setAttribute("aria-label", b.title); b.setAttribute("aria-pressed", "false");
    b.onclick = () => { const on = i.type === "password"; i.type = on ? "text" : "password"; b.classList.toggle("on", on); b.setAttribute("aria-pressed", String(on)); };
    const w = document.createElement("span"); w.className = "pw"; i.before(w); w.append(i, b);
  });
}


// How players reach a server, in short: for the top of its page.
function serverAddress(s) {
  const here = location.hostname, local = ["localhost", "127.0.0.1", "::1", "[::1]"].includes(here), host = here || "localhost";
  if (s.edition === "bot") return { text: `${host}:${s.port}`, note: "Web page", open: `http://${host}:${s.port}` };
  if (s.behind_proxy && s.behind_proxy.length) return { text: s.behind_proxy.join(", "), note: "Players join through this proxy", plain: true };
  const bedrock = s.edition === "bedrock" || s.flavor === "waterdogpe";
  const text = bedrock || s.port === 25565 ? host : `${host}:${s.port}`;
  return { text, note: (bedrock ? `Port ${s.port}` : s.bedrock_port ? `Bedrock: port ${s.bedrock_port}` : "Java players") + (local ? ", on this computer" : "") };
}

// ---------- form pieces ----------
const field = (name, label, help, value, attrs = "") => `<label><span><b>${esc(label)}</b></span><input name="${name}" value="${esc(value)}" ${attrs}>${help ? `<small>${esc(help)}</small>` : ""}</label>`;
const toggle = (name, label, on, help = "") => `<label class="switch-row"><input type="checkbox" name="${name}" ${on ? "checked" : ""}><span class="switch"></span><span class="sw-text">${esc(label)}${help ? `<small>${esc(help)}</small>` : ""}</span></label>`;
const yesNo = (attrs, on, html) => `<label class="check"><input type="checkbox" ${attrs} ${on ? "checked" : ""}> <span>${html}</span></label>`;
const pickFile = (label, attrs, cls = "btn-primary") => `<label class="btn ${cls}" tabindex="0" role="button">${icon("upload")}${label}<input type="file" hidden ${attrs}></label>`;
const dangerCard = (what, text) => `<section class="card danger-card"><h2>Delete this ${what}</h2><p class="muted small">${text}</p>
  ${yesNo('id="del-b"', false, "Also delete its backups")}<button class="btn-red" id="del">${icon("trash")}Delete this ${what}</button></section>`;
// Shows a Save bar that stays in view, and says when something isn't saved yet.
function watchForm(f) {
  const bar = $(".save-bar", f), note = $(".save-note", f), text = note.innerHTML;
  const mark = () => { bar.classList.add("dirty"); note.textContent = "You have changes that aren't saved yet."; };
  f.addEventListener("input", mark); f.addEventListener("change", mark);
  return () => { bar.classList.remove("dirty"); note.innerHTML = text; };
}
function presetGrid() {
  const ic = { restart: "restart", backup: "archive", stop: "stop", start: "play" };
  return `<div class="preset-grid">${PRESETS.map((p, i) => `<button class="preset" data-p="${i}">${icon(ic[p.action])}<span><b>${esc(p.label)}</b><small>${p.once ? "One time" : "Repeats"}</small></span></button>`).join("")}</div>`;
}
// The value under the mouse, or under a finger.
function bindCharts(root) {
  $$(".chart-box", root).forEach((box) => {
    const pts = JSON.parse(box.dataset.points), svg = $("svg", box), tip = $(".chart-tip", box), at = $(".chart-at", box), dot = $(".chart-dot", box);
    box.onpointermove = (e) => {
      const r = svg.getBoundingClientRect(), k = 460 / r.width, mx = (e.clientX - r.left) * k;
      const p = pts.reduce((a, b) => (Math.abs(b[0] - mx) < Math.abs(a[0] - mx) ? b : a));
      box.classList.add("on"); tip.textContent = p[2];
      at.setAttribute("x1", p[0]); at.setAttribute("x2", p[0]); dot.setAttribute("cx", p[0]); dot.setAttribute("cy", p[1]);
      const w = tip.offsetWidth; tip.style.left = Math.max(0, Math.min(r.width - w, p[0] / k - w / 2)) + "px";
    };
    box.onpointerleave = () => box.classList.remove("on");
  });
}

const catRow = (c) => `<tr><td><input class="n" aria-label="Name" value="${esc(c.name)}"></td><td><input class="d" aria-label="Description" value="${esc(c.description)}"></td><td><input class="r mono" aria-label="GitHub repo" value="${esc(c.repo)}" placeholder="owner/repo"></td><td class="actions"><button class="btn-icon danger" data-crm title="Remove" aria-label="Remove">${icon("x")}</button></td></tr>`;





// ---------- routing ----------
const routes = [
  [/^#\/login$/, pageLogin],
  [/^#\/setup$/, pageSetup],
  [/^#\/status$/, pageStatus],
  [/^#\/?$/, pageDashboard],
  [/^#\/dashboard$/, pageDashboard],
  [/^#\/server\/([^/]+)(?:\/(\w+))?$/, pageServer],
  [/^#\/users$/, pageUsers],
  [/^#\/settings$/, pageSettings],
  [/^#\/account$/, pageAccount],
  [/^#\/audit$/, pageAudit],
  [/^#\/extensions$/, pageExtensions],
  [/^#\/extension\/([a-z0-9-]+)$/, pageExtension],
];

async function router() {
  clearPage();
  const at = location.hash, hash = at || "#/";
  busy(true);
  try {
    if (!["#/login", "#/setup", "#/status"].includes(hash) && !state.me) {
      try {
        const s = await api("GET", "/setup", undefined, { quiet401: true });
        if (s.needs_setup) { location.hash = "#/setup"; return; }
        state.me = await api("GET", "/me", undefined, { quiet401: true });
      } catch { location.hash = "#/login"; return; }
    }
    if (state.me && state.me.disclaimer_needed && !["#/login", "#/setup", "#/status"].includes(hash)) {
      if (!(await showDisclaimer())) return;
    }
    for (const [re, fn] of routes) {
      const m = hash.match(re);
      // A page that was left before it finished loading has nothing to complain about.
      if (m) { try { await fn(...m.slice(1)); } catch (e) { if (location.hash === at) toast(e.message, true); } return; }
    }
    location.hash = "#/";
  } finally { if (location.hash === at) busy(false); }
}
window.addEventListener("hashchange", router);
window.addEventListener("load", async () => { await loadLook(); router(); });

// ---------- shell ----------
// Thrown when you went to another page while this one was still loading, so it doesn't cover the new one.
const LEFT = new Error("Another page was opened");
window.addEventListener("unhandledrejection", (e) => { if (e.reason === LEFT) e.preventDefault(); });
function stillOn(active) {
  const h = location.hash, [, a = "dashboard", b] = h.split("/");
  return active === (a === "server" ? b : a === "extension" ? "ext:" + b : a || "dashboard");
}
async function shell(active, html) {
  try { state.servers = await api("GET", "/servers"); } catch { state.servers = []; }
  const isBot = (s) => s.edition === "bot";
  const here = (k) => (active === k ? `class="active" aria-current="page"` : "");
  const item = (k, href, ic, label) => `<a href="${href}" ${here(k)}>${icon(ic)}<span class="ellip">${label}</span></a>`;
  const linkTo = (s) => `<a href="#/server/${s.id}" ${here(s.id)} title="${esc(s.name)}"><span class="dot ${s.status}"></span><span class="ellip">${esc(s.name)}</span></a>`;
  try { state.extPages = (await api("GET", "/extensions/pages")).pages; } catch { state.extPages = []; }
  if (!stillOn(active)) throw LEFT;
  const extLinks = state.extPages.map((x) => item("ext:" + x.id, `#/extension/${esc(x.id)}`, "puzzle", esc(x.name))).join("");
  const serverLinks = state.servers.filter((s) => !isBot(s)).map(linkTo).join("");
  const botLinks = state.servers.filter(isBot).map(linkTo).join("");
  const scrolled = $(".nav") ? $(".nav").scrollTop : 0;
  const me = state.me;
  $("#app").innerHTML = `
  <div class="layout">
    <aside class="sidebar" id="sidebar">
      <a class="brand" href="#/dashboard">${brandHtml()}</a>
      <nav class="nav" aria-label="Menu">
        ${item("dashboard", "#/dashboard", "grid", "Dashboard")}
        <div class="nav-servers">
          <div class="nav-title"><span>Servers</span>${isAdmin() ? `<details class="menu"><summary class="nav-add" title="Add a server" aria-label="Add a server">${icon("plus")}</summary><div class="menu-pop">
            <button id="nav-create">${icon("plus")}Create a server</button><button id="nav-import">${icon("import")}Import a server</button><button id="nav-network">${icon("network")}Velocity network</button></div></details>` : ""}</div>
          ${serverLinks || `<div class="nav-none">No servers yet</div>`}
          <div class="nav-title"><span>Bots</span>${isAdmin() ? `<button class="nav-add" id="nav-bot" title="Create a bot" aria-label="Create a bot">${icon("plus")}</button>` : ""}</div>
          ${botLinks || `<div class="nav-none">No bots yet</div>`}</div>
        ${extLinks ? `<div class="nav-title"><span>From extensions</span></div>${extLinks}` : ""}
        <div class="nav-title"><span>Panel</span></div>
        ${isAdmin() ? item("users", "#/users", "users", "Users") + item("extensions", "#/extensions", "puzzle", "Extensions") + item("audit", "#/audit", "log", "Audit log") + item("settings", "#/settings", "sliders", "Panel settings") : ""}
        ${item("account", "#/account", "user", "My account")}
      </nav>
      <div class="sidebar-foot" id="side-foot">${footHtml()}</div>
    </aside>
    <div class="nav-shade" id="nav-shade"></div>
    <div class="main">
      <header class="topbar">
        <button class="btn-icon" id="nav-toggle" aria-label="Menu" aria-controls="sidebar" aria-expanded="false">${icon("menu")}</button>
        <div class="crumb" id="crumb"></div>
        <details class="menu user-menu"><summary aria-label="Your account"><span class="avatar">${esc([...me.username][0].toUpperCase())}</span><span class="user-name">${esc(me.username)}</span>${icon("chevron")}</summary>
          <div class="menu-pop right"><div class="menu-head"><b>${esc(me.username)}</b><span class="muted small">${me.role === "admin" ? "Admin" : "User"}</span></div>
            <a href="#/account">${icon("user")}My account</a><button id="logout">${icon("logout")}Sign out</button></div></details>
      </header>
      <main class="content">${html}</main>
    </div>
  </div>`;
  $(".nav").scrollTop = scrolled;
  const on = $(".nav a.active"); if (on) on.scrollIntoView({ block: "nearest" });
  $("#nav-toggle").onclick = () => navOpen(!document.body.classList.contains("nav-open"));
  $("#nav-shade").onclick = () => navOpen(false);
  const opens = { "nav-create": createServerModal, "nav-network": networkModal, "nav-bot": createBotModal, "nav-import": importModal };
  for (const [id, fn] of Object.entries(opens)) if ($("#" + id)) $("#" + id).onclick = () => { navOpen(false); run(fn); };
  loadVersion().then(() => { if ($("#side-foot")) $("#side-foot").innerHTML = footHtml(); });
  $("#logout").onclick = async () => { await run(() => api("POST", "/logout")); state.me = null; location.hash = "#/login"; };
}

// A coloured tile with an add-on's initials, for add-ons with no picture.
function phIcon(name, cls) {
  const n = String(name || "?").replace(/[^\p{L}\p{N} ]/gu, " ").trim() || "?";
  const words = n.split(/\s+/).filter((w) => !/^(the|of|and|add|on|addon|for|a)$/i.test(w));
  const letters = ((words[0] || n)[0] + (words[1] ? words[1][0] : "")).toUpperCase();
  let h = 0; for (const c of n) h = (h * 31 + c.codePointAt(0)) >>> 0;
  return `<div class="${cls}" style="--ph-h:${h % 360}">${esc(letters)}</div>`;
}

// WaterdogPE: its own settings from config.yml.
async function drawWaterdogSettings(s) {
  const box = $("#wd-settings"); if (!box) return;
  let r; try { r = await api("GET", `/servers/${s.id}/waterdog`); } catch (e) { box.innerHTML = `<h2>WaterdogPE settings</h2><div class="muted small">${esc(e.message)}</div>`; return; }
  const w = r.settings;
  box.innerHTML = `<h2>WaterdogPE settings</h2>
    <form id="wd-form"><div class="form-grid">
      ${field("motd", "Server list message", "The first line players see in their server list. § colour codes work.", w.motd, 'maxlength="120"')}
      ${field("sub_motd", "Second line", "", w.sub_motd, 'maxlength="120"')}
      ${field("name", "Name in the pause menu", "", w.name, 'maxlength="60"')}
      ${field("max_players", "Max players", "For the whole network", w.max_players, 'type="number" min="1" max="10000"')}
    </div>
    <label class="switch-row" style="margin-top:6px"><input type="checkbox" name="online_mode" ${w.online_mode ? "checked" : ""}><span class="switch"></span>Check Xbox sign-ins (online mode)</label>
    <p class="muted small" style="margin:4px 0 10px">Leave this on. When it's off, anyone can join with any name.</p>
    <button class="btn-primary">Save</button> <span class="muted small">${r.exists ? "Saved in config.yml. Restart the proxy to use it." : "Rusty Panel makes config.yml now. Restart the proxy to use it."} Other settings are in config.yml in Files.</span></form>`;
  $("#wd-form").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (!f.online_mode.checked && !(await confirmBox("Turn off the Xbox sign-in check?", "Anyone who can reach the proxy could join with any name, even yours. Only do this for a network that only your friends can reach.", "Turn it off", true))) return;
    const body = { motd: f.motd.value, sub_motd: f.sub_motd.value, name: f.name.value, max_players: Number(f.max_players.value) || 20, online_mode: f.online_mode.checked };
    if (await run(() => api("PUT", `/servers/${s.id}/waterdog`, body), "WaterdogPE settings saved. Restart the proxy to use them.")) drawWaterdogSettings(s);
  };
}

// WaterdogPE: config.yml itself, without its comment lines.
async function drawWaterdogFile(s) {
  const box = $("#wd-file"); if (!box) return;
  let r; try { r = await api("GET", `/servers/${s.id}/waterdog/config`); } catch (e) { box.innerHTML = `<h2>Settings file (config.yml)</h2><div class="muted small">${esc(e.message)}</div>`; return; }
  box.innerHTML = `<div class="card-head"><h2>Settings file (config.yml)</h2><div class="row"><button type="button" class="btn-sm" id="wdf-reload">Reload</button><button type="button" class="btn-primary btn-sm" id="wdf-save">Save</button></div></div>
    ${r.exists ? `<textarea id="wdf-text" class="mono" spellcheck="false" rows="22" style="tab-size:2">${esc(r.text)}</textarea>
    <p class="muted small" style="margin:8px 0 0">The # comment lines are hidden. Use spaces, not tabs. Saving keeps the old file as config.yml.bak. Restart the proxy to use your changes. Rusty Panel still sets the port, the servers behind the proxy and who can use /server each time the proxy starts.</p>`
      : `<div class="muted small">WaterdogPE makes config.yml the first time the proxy starts. Start it once, then edit it here.</div>`}`;
  $("#wdf-reload").onclick = () => drawWaterdogFile(s);
  const t = $("#wdf-text");
  if (t) t.onkeydown = (e) => { if (e.key === "Tab") { e.preventDefault(); const a = t.selectionStart; t.setRangeText("  ", a, t.selectionEnd, "end"); } };
  $("#wdf-save").onclick = async () => {
    if (!t) return;
    if (await run(() => api("PUT", `/servers/${s.id}/waterdog/config`, { text: t.value }), "config.yml saved. Restart the proxy to use it.")) { drawWaterdogFile(s); drawWaterdogSettings(s); }
  };
}

// WaterdogPE: its plugins, in Config too.
async function drawProxyPlugins(s) {
  const box = $("#wd-plugins"); if (!box) return;
  const r = await api("GET", `/servers/${s.id}/addons/installed`);
  box.innerHTML = `<div class="card-head"><h2>Plugins</h2><div class="row">
      <button type="button" class="btn-sm" id="wdp-find">Find plugins</button>
      ${pickFile("Upload .jar", `id="wdp-up" multiple accept=".jar"`, "btn-sm btn-primary")}</div></div>
    ${r.items.length ? `<div class="addon-list">${r.items.map((i) => `<div class="addon-row">${phIcon(i.name, "addon-icon ph")}<div class="addon-main"><div class="addon-name">${esc(i.name)}</div><div class="addon-desc mono">${esc(i.file)}</div></div><button type="button" class="btn-sm btn-quiet" data-wdrm="${esc(i.id)}" data-name="${esc(i.name)}">Remove</button></div>`).join("")}</div>`
      : emptyBox("store", "No plugins yet", "Find WaterdogPE plugins on CloudburstMC, then upload the .jar here.")}
    <p class="muted small" style="margin:8px 0 0">Plugins are in the plugins folder. Restart the proxy after adding or removing one. Each plugin's own settings are in plugins/its name/config.yml in Files.</p>`;
  $("#wdp-find").onclick = () => { sessionStorage.setItem("addonView", "browse"); location.hash = `#/server/${s.id}/addons`; };
  $("#wdp-up").onchange = async (e) => { const fd = new FormData(); for (const file of e.target.files) fd.append("file", file, file.name); await run(() => api("POST", `/servers/${s.id}/addons/upload`, fd), "Uploaded. Restart the proxy to load it."); drawProxyPlugins(s); };
  $$("[data-wdrm]").forEach((b) => (b.onclick = async () => { if (await confirmBox("Remove " + b.dataset.name + "?", "It's taken off the proxy. Restart the proxy afterwards.", "Remove")) { await run(() => api("POST", `/servers/${s.id}/addons/remove`, { ids: [b.dataset.wdrm] }), "Removed"); drawProxyPlugins(s); } }));
}

// Bedrock servers written in PHP, with PocketMine plugins and Java-like commands.
const isPhp = (s) => ["betteraltay", "pocketmine"].includes(s.flavor);

// WaterdogPE: which Bedrock servers are behind the proxy, and who may use /server.
async function drawProxyOptions(s) {
  const box = $("#proxy-opts"); if (!box) return;
  const vel = s.flavor === "velocity";
  const [servers, flavors] = await Promise.all([api("GET", "/servers"), api("GET", "/flavors")]);
  const all = servers.filter((x) => (vel ? x.edition === "java" && flavors.behind_velocity.includes(x.flavor) : x.edition === "bedrock"));
  const picked = (s.proxy_servers || []).filter((id) => all.some((x) => x.id === id));
  const order = [...picked, ...all.filter((x) => !picked.includes(x.id)).map((x) => x.id)];
  const byId = Object.fromEntries(all.map((x) => [x.id, x]));
  box.innerHTML = `<h2>Servers behind this proxy</h2>
    <p class="muted small" style="margin:0 0 10px">Tick the ${vel ? "Paper, Purpur, Leaf or Folia" : "Bedrock"} servers players can reach through this proxy. Players join the first one (your lobby), and move with <span class="mono">/server name</span>. Use the arrows to change the order.</p>
    ${all.length ? `<div class="addon-list" id="px-list">${order.map((id, i) => { const x = byId[id]; return `<label class="addon-row" data-id="${esc(id)}">
      <input type="checkbox" class="sel" ${picked.includes(id) ? "checked" : ""}>
      ${kindTile(x)}
      <div class="addon-main"><div class="addon-name">${esc(x.name)} <span class="muted small mono">/server ${esc(proxyName(x.name))}</span></div>
        <div class="addon-desc">${esc(x.flavor_label)}, port ${x.port}</div></div>
      <button type="button" class="btn-sm btn-quiet" data-up title="Move up" aria-label="Move up">${icon("up")}</button><button type="button" class="btn-sm btn-quiet" data-down title="Move down" aria-label="Move down">${icon("down")}</button></label>`; }).join("")}</div>`
      : emptyBox("server", vel ? "No servers for it yet" : "No Bedrock servers yet", vel ? "Make a Paper server first." : "Make a Bedrock, PocketMine or BetterAltay server first.")}
    ${vel ? `<p class="muted small" style="margin:10px 0">Rusty Panel writes these servers in velocity.toml when the proxy starts, and connects them safely (Velocity's modern forwarding): the proxy checks Minecraft accounts, and the servers behind it only let players in who came through it. When you untick a server, it goes back to checking accounts itself at its next start.</p>` : `
    <label class="switch-row" style="margin-top:12px"><input type="checkbox" id="px-all" ${s.proxy_everyone_server ? "checked" : ""}><span class="switch"></span>Everyone can use /server to switch</label>
    <label><span><b>These players can always use /server</b></span>
      <textarea id="px-players" rows="3" class="mono" placeholder="Ayoub Mcraft">${esc((s.proxy_server_players || []).join("\n"))}</textarea><small>One name per line, spaces are fine. They can also see who's on with /wdlist.</small></label>
    <p class="muted small" style="margin:6px 0 10px">Behind the proxy, the proxy checks Xbox sign-ins, so Rusty Panel turns that check off on the servers you tick, at their next start, and back on if you untick them. Players should join through the proxy only, so don't forward those servers' own ports on your router.</p>`}
    <button class="btn-primary" id="px-save">Save</button> <span class="muted small">Restart the proxy and the servers you changed afterwards.</span>`;
  const list = $("#px-list");
  if (list) {
    list.onclick = (e) => {
      const b = e.target.closest("[data-up],[data-down]"); if (!b) return;
      e.preventDefault();
      const row = b.closest(".addon-row");
      if (b.hasAttribute("data-up") && row.previousElementSibling) row.parentNode.insertBefore(row, row.previousElementSibling);
      if (b.hasAttribute("data-down") && row.nextElementSibling) row.parentNode.insertBefore(row.nextElementSibling, row);
    };
  }
  $("#px-save").onclick = async () => {
    const ids = list ? [...list.querySelectorAll(".addon-row")].filter((r) => r.querySelector(".sel").checked).map((r) => r.dataset.id) : [];
    const r = await run(() => api("PUT", `/servers/${s.id}`, vel ? { proxy_servers: ids } : { proxy_servers: ids, proxy_everyone_server: $("#px-all").checked, proxy_server_players: $("#px-players").value.split("\n").map((x) => x.trim()).filter(Boolean) }), "Saved. Restart the proxy to use it.");
    if (r) { Object.assign(s, r); drawProxyOptions(s); }
  };
}

// The name WaterdogPE knows a server by, as Rusty Panel writes it in config.yml.
function proxyName(name) {
  const out = String(name || "").trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  return out || "server";
}

// Bedrock world options: Beta APIs, which can only be turned on.
async function drawWorldOptions(s) {
  const box = $("#world-opts"); if (!box) return;
  let b; try { b = await api("GET", `/servers/${s.id}/beta-apis`); } catch (e) { box.innerHTML = `<h2>World options</h2><div class="muted small">${esc(e.message)}</div>`; return; }
  const state = b.on
    ? (b.pending ? `<span class="tag">Waiting</span> It turns on once the world exists: start the server, stop it, then start it again.` : `<span class="tag">On</span> This world uses Beta APIs. It can't be turned off.`)
    : `Off.`;
  box.innerHTML = `<h2>World options</h2>
    <label class="switch-row"><input type="checkbox" id="beta-apis" ${b.on ? "checked disabled" : ""}><span class="switch"></span><b>Beta APIs</b></label>
    <p class="muted small" style="margin:6px 0 4px">Lets add-ons use Minecraft's beta script features (the Beta APIs experiment). Many script add-ons need it.</p>
    <p class="small" style="margin:0">${state}</p>
    ${b.on ? "" : `<p class="muted small" style="margin:6px 0 0">One way only: once it's on, it can't be turned off, like in Minecraft itself. Rusty Panel keeps a copy of the old world settings as level.dat.before-beta.</p>`}`;
  const cb = $("#beta-apis"); if (!cb || b.on) return;
  cb.onchange = async () => {
    cb.checked = false;
    if (!(await confirmBox("Turn on Beta APIs for this world?", "This can't be undone. The world will always use Beta APIs, and Rusty Panel won't let you turn it off again. Make a backup first if you're not sure.", "Turn on for good", true))) return;
    if (await run(() => api("POST", `/servers/${s.id}/beta-apis`), "Beta APIs is on")) drawWorldOptions(s);
  };
}

// ---------- version and copyright ----------
async function loadVersion(refresh) {
  if (state.version && !refresh) return state.version;
  try { state.version = await api("GET", "/version" + (refresh ? "?refresh=true" : "")); } catch { /* signed out or offline */ }
  return state.version;
}
function footHtml() {
  const v = state.version;
  const docsLink = `<a class="docs-link" href="https://rusty-panel.vercel.app/docs.html" target="_blank" rel="noopener" title="Guides on the Rusty Panel website">${icon("book")}Docs${icon("external", "tiny")}</a>`;
  if (!v) return `${docsLink}<div>Rusty Panel</div>`;
  const update = v.update_available ? `<a class="update-pill" href="#/settings" title="See what's new and how to update">${icon("update")}Update to ${esc(v.latest)}</a>` : "";
  return `${update}${docsLink}<div>Rusty Panel <span class="mono">v${esc(v.current)}</span></div><div class="copy">${esc(v.copyright)}</div>`;
}
function aboutCard(v) {
  const when = v.checked_at ? fmtDate(Number(v.checked_at)) : "";
  const status = !v.checking ? `<span class="muted">Update checks are off (RUSTY_UPDATE_CHECK=off).</span>`
    : v.error ? `<span class="muted">Couldn't check for a newer version: ${esc(v.error)}.</span>`
    : v.update_available ? `<span class="tag">New</span> Rusty Panel <b>${esc(v.latest)}</b> is out${v.latest_date ? `, from ${esc(v.latest_date)}` : ""}.`
    : `<span class="ok-text">${icon("check")}You have the newest version.</span>`;
  return `<section class="card" id="about"><div class="card-head"><h2>About Rusty Panel</h2><button class="btn-sm" id="check-update">${icon("update")}Check now</button></div>
    <div class="kv">
      <div><span>This version</span><div class="big mono">${esc(v.current)}</div></div>
      <div><span>Newest version</span><div class="big mono">${esc(v.latest || "?")}</div></div>
      <div><span>Last checked</span><div>${esc(when || "Not yet")}</div></div>
    </div>
    <p>${status}</p>
    ${v.notes ? `<p class="muted small">${esc(v.notes)}</p>` : ""}
    ${v.update_available ? `<div class="note">To update, run the install line again on the computer that runs Rusty Panel:<pre class="mono">curl -fsSL https://rusty-panel.vercel.app/install.sh | sh</pre>If you built it from the code with Docker Compose, run <span class="mono">git pull</span> and then <span class="mono">docker compose up -d --build</span> in its folder.</div>` : ""}
    <p class="muted small foot-note">${esc(v.copyright)}. Free and open source under the ${esc(v.license)} (GPLv3), with no warranty.${v.source ? ` <a href="${esc(v.source)}" target="_blank" rel="noopener">Source code on GitHub</a>.` : ""}</p></section>`;
}

// ---------- first-time disclaimer ----------
// Shown once to each user, before anything else, until they accept it.
function showDisclaimer() {
  return new Promise((resolve) => {
    const box = document.createElement("div");
    box.className = "disclaimer-back";
    box.innerHTML = `<div class="disclaimer" role="dialog" aria-modal="true" aria-labelledby="dis-title">
      <h2 id="dis-title">Disclaimer: please read before you start</h2>
      <p>Please read this once. Rusty Panel shows it to each user the first time they sign in.</p>
      <ul>
        <li><b>Not an official Minecraft product.</b> Rusty Panel isn't made, approved or supported by Mojang or Microsoft. Minecraft is a trademark of Mojang AB.</li>
        <li><b>The Minecraft EULA applies.</b> Running a Minecraft server means you agree to the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft End User License Agreement</a> and Mojang's server rules.</li>
        <li><b>Use it at your own risk.</b> Rusty Panel is free, open source software under the GNU General Public License version 3 (GPLv3), given "as is", with no warranty of any kind. Its source code is on <a href="https://github.com/ayoubjardak-stack/rusty-panel" target="_blank" rel="noopener">GitHub</a>.</li>
        <li><b>The author isn't responsible for anything that happens.</b> That includes lost or broken worlds, lost data or backups, crashes, downtime, hacked servers, damage to your computer, or any other loss, however it happens. You are responsible for your servers and what happens on them.</li>
        <li><b>Back up often.</b> Make backups in the Backups tab and keep copies somewhere else, before updates and big changes.</li>
        <li><b>Add-ons come from other people.</b> Plugins, mods and add-ons from the store or uploads are made by third parties. Only install what you trust.</li>
        <li><b>Keep the panel safe.</b> Use a strong password, turn on two-factor sign-in in My account, and don't open the panel's port to the internet unless you need to.</li>
      </ul>
      <p class="muted small">© 2026 Ayoub Jardak</p>
      <div class="modal-foot"><button type="button" id="dis-out">Sign out</button><button type="button" class="btn-primary" id="dis-ok">I understand and accept</button></div>
    </div>`;
    document.body.appendChild(box);
    $("#dis-ok").focus();
    $("#dis-ok").onclick = async () => {
      $("#dis-ok").disabled = true;
      try { state.me = await api("POST", "/me/disclaimer"); box.remove(); resolve(true); }
      catch (e) { toast(e.message, true); $("#dis-ok").disabled = false; }
    };
    $("#dis-out").onclick = async () => {
      try { await api("POST", "/logout"); } catch {}
      state.me = null; box.remove(); resolve(false); location.hash = "#/login";
    };
  });
}

// ---------- login and setup ----------
function authPage(title, sub, button, submit) {
  const signIn = button === "Sign in";
  $("#app").innerHTML = `<div class="center-page auth-page"><div class="card auth-card">
    <div class="brand">${brandHtml()}</div>
    <h1>${esc(title)}</h1><p class="muted">${esc(sub)}</p>
    <form id="f">
      <label><span>Username</span><input name="username" autocomplete="username" autocapitalize="none" spellcheck="false" required></label>
      <label><span>Password</span><input name="password" type="password" autocomplete="${signIn ? "current-password" : "new-password"}" required></label>
      ${signIn ? "" : `<label><span>Password again</span><input name="password2" type="password" autocomplete="new-password" required></label>`}
      <button type="submit" class="btn-primary btn-wide">${esc(button)}</button>
    </form>${signIn ? `<p class="auth-foot"><a href="#/status">See which servers are online</a></p>` : ""}</div></div>`;
  passwordEye($("#f"));
  if (matchMedia("(hover: hover)").matches) $("#f").username.focus();
  $("#f").onsubmit = async (e) => {
    e.preventDefault();
    const f = Object.fromEntries(new FormData(e.target)), b = $("button[type=submit]", e.target);
    if (f.password2 !== undefined && f.password !== f.password2) return toast("The passwords don't match", true);
    b.disabled = true;
    const me = await run(() => submit(f));
    b.disabled = false;
    if (me && me.need_code) return codeStep(f, submit);
    if (me) { state.me = me; location.hash = "#/dashboard"; }
  };
}
function codeStep(f, submit) {
  const card = $(".auth-card");
  card.querySelector("h1").textContent = "Two-factor sign-in";
  card.querySelector("p.muted").textContent = "Type the 6-digit code from your authenticator app. Lost your phone? Type one of your recovery codes.";
  $("#f").outerHTML = `<form id="f2"><label><span>Code</span><input name="code" class="code-input" autocomplete="one-time-code" inputmode="numeric" required autofocus></label>
    <button class="btn-primary btn-wide">Sign in</button></form>`;
  $("#f2 input").focus();
  $("#f2").onsubmit = async (e) => {
    e.preventDefault();
    const me = await run(() => submit({ ...f, code: e.target.code.value }));
    if (me && !me.need_code) { state.me = me; location.hash = "#/dashboard"; }
  };
}
async function pageLogin() {
  try { const s = await api("GET", "/setup"); if (s.needs_setup) { location.hash = "#/setup"; return; } } catch {}
  authPage("Sign in", "Sign in to manage your Minecraft servers.", "Sign in", (f) => api("POST", "/login", { username: f.username, password: f.password, code: f.code }, { quiet401: true }));
}
async function pageSetup() {
  authPage("Welcome to " + state.look.panel_name, "Create the first admin account. You can add more users later.", "Create admin",
    (f) => api("POST", "/setup", { username: f.username, password: f.password }));
}

// ---------- dashboard ----------
async function pageDashboard() {
  await shell("dashboard", `
    ${pageHead("Dashboard", "", isAdmin() ? `<button id="new-import">${icon("import")}Import</button><button id="new-network" title="A proxy and two Paper servers with plugins, set up for you">${icon("network")}Velocity network</button><button class="btn-primary" id="new-server">${icon("plus")}Create server</button>` : "")}
    <div class="stats" id="host-stats"></div>
    <section class="card flush">
      <div class="card-head"><h2>Servers <span class="count" id="n-servers"></span></h2><label class="search" id="srv-q" style="display:none">${icon("search")}<input placeholder="Find a server" aria-label="Find a server" type="search"></label></div>
      <div id="server-table">${loading}</div>
    </section>
    <section class="card flush">
      <div class="card-head"><h2>Bots <span class="count" id="n-bots"></span></h2>${isAdmin() ? `<button class="btn-sm" id="new-bot">${icon("plus")}Create bot</button>` : ""}</div>
      <div id="bot-table"></div>
    </section>`);
  $("#crumb").textContent = "Dashboard";
  const create = { "new-server": createServerModal, "new-import": importModal, "new-network": networkModal, "new-bot": createBotModal };
  for (const [id, fn] of Object.entries(create)) if ($("#" + id)) $("#" + id).onclick = () => run(fn);
  const q = $("#srv-q input");
  const nameCell = (s, sub) => `<td class="c-name"><a class="srv" href="#/server/${s.id}">${kindTile(s)}<span><b>${esc(s.name)}</b><small>${sub}</small></span></a></td>`;
  const use = (s, v) => (s.status === "running" || s.status === "starting" ? v : `<span class="muted">-</span>`);
  const cpu = (s) => `<td class="c-use">${use(s, s.cpu.toFixed(0) + "%" + meter(s.cpu))}</td>`;
  const mem = (s) => `<td class="c-use">${s.memory_used ? fmtBytes(s.memory_used) + (s.edition === "java" && s.memory_mb ? meter((s.memory_used / 1048576 / s.memory_mb) * 100) : "") : `<span class="muted">-</span>`}</td>`;
  // The list is there already, since the menu needed it, so it's shown before the computer's numbers arrive.
  const draw = async () => {
    const [sys, everything] = await Promise.all([api("GET", "/system"), api("GET", "/servers")]);
    if ($("#host-stats")) show(everything, sys);
  };
  const show = (everything, sys) => {
    state.servers = everything;
    everything.forEach(syncNavDot);
    const all = everything.filter((s) => s.edition !== "bot"), bots = everything.filter((s) => s.edition === "bot");
    $("#srv-q").style.display = all.length > 6 ? "" : "none";
    const want = q.value.trim().toLowerCase();
    const servers = want ? all.filter((s) => `${s.name} ${s.flavor_label} ${s.port}`.toLowerCase().includes(want)) : all;
    const memPct = sys && sys.memory_total ? (sys.memory_used / sys.memory_total) * 100 : 0;
    const online = all.filter((s) => s.count_players).reduce((n, s) => n + s.players.length, 0);
    const stat = (ic, label, value, more) => `<div class="stat"><div class="label">${icon(ic)}${label}</div><div class="value">${value}</div>${more}</div>`;
    if (sys) paint($("#host-stats"), stat("cpu", "CPU", `${sys.cpu.toFixed(0)}%`, meter(sys.cpu))
      + stat("memory", "Memory", `${fmtBytes(sys.memory_used)} <small>of ${fmtBytes(sys.memory_total)}</small>`, meter(memPct))
      + stat("server", bots.length ? "Servers and bots" : "Servers", `${sys.running} <small>of ${sys.servers} online</small>`, meter(sys.servers ? (sys.running / sys.servers) * 100 : 0).replace("hot", ""))
      + stat("users", "Players online", online, `<div class="muted small">${online ? "right now" : "Nobody is playing"}</div>`));
    $("#n-servers").textContent = all.length || ""; $("#n-bots").textContent = bots.length || "";
    if (paint($("#server-table"), servers.length ? `<table>
      <thead><tr><th>Name</th><th>Status</th><th>Players</th><th>CPU</th><th>Memory</th><th class="c-port">Port</th><th></th></tr></thead>
      <tbody>${servers.map((s) => `<tr>
        ${nameCell(s, kindLine(s))}
        <td>${badge(s.status, statusWord(s))}</td>
        <td class="nowrap">${s.players.length}${s.max_players ? ` <span class="muted">/ ${s.max_players}</span>` : ""}</td>
        ${cpu(s)}${mem(s)}
        <td class="mono c-port">${s.port}${s.edition === "bedrock" ? `<span class="muted">/udp</span>` : ""}</td>
        <td class="actions">${powerButtons(s, true)}</td></tr>`).join("")}</tbody></table>`
      : want ? emptyBox("search", "No server matches that") : emptyBox("server", "No servers yet", isAdmin() ? "Make your first Minecraft server, or import one you already have." : "Ask an admin to give you a server.", isAdmin() ? `<button class="btn-primary" data-first>${icon("plus")}Create server</button>` : ""))) {
      bindPower($("#server-table"), draw);
      if ($("[data-first]")) $("[data-first]").onclick = () => run(createServerModal);
    }
    if (paint($("#bot-table"), bots.length ? `<table>
      <thead><tr><th>Name</th><th>Status</th><th>CPU</th><th>Memory</th><th></th></tr></thead>
      <tbody>${bots.map((s) => `<tr>${nameCell(s, esc(langName(s)))}<td>${badge(s.status, statusWord(s))}</td>${cpu(s)}${mem(s)}
        <td class="actions">${powerButtons(s, true)}</td></tr>`).join("")}</tbody></table>`
      : emptyBox("bot", "No bots yet", isAdmin() ? "A bot can be a Discord bot or any other program, in Python, Node.js, Rust, Go or Java." : ""))) bindPower($("#bot-table"), draw);
  };
  q.oninput = () => show(state.servers);
  show(state.servers);
  await draw();
  every(4000, () => draw().catch(() => {}));
}

function powerButtons(s, small = false) {
  const c = small ? "btn-sm " : "";
  const busy = ["installing", "starting", "stopping"].includes(s.status);
  const b = (cls, ic, label, attrs) => `<button class="${c}${cls}" ${/title=/.test(attrs) ? "" : `title="${label}"`} ${attrs}>${icon(ic)}${label}</button>`;
  return `${s.status === "stopped" ? b("btn-green", "play", "Start", `data-power="start" data-id="${s.id}"`) : ""}
    ${s.status === "running" || s.status === "starting" ? b("", "restart", "Restart", `data-power="restart" data-id="${s.id}"`) + b("btn-red", "stop", "Stop", `data-power="stop" data-id="${s.id}"`) : ""}
    ${busy && s.status !== "installing" ? b("", "x", "Kill", `data-power="kill" data-id="${s.id}" title="Force the process to end"`) : ""}
    ${s.status === "installing" || s.status === "starting" ? b("btn-red", "x", `Cancel ${s.status === "starting" ? "start" : s.edition === "bot" ? "setup" : "download"}`, `data-cancel="${s.id}" title="Stop it"`) : ""}`;
}
function bindPower(root, after) {
  $$("[data-cancel]", root).forEach((b) => (b.onclick = async () => {
    b.disabled = true;
    await run(() => api("POST", `/servers/${b.dataset.cancel}/cancel`), "Cancelling");
    after && after();
  }));
  $$("[data-power]", root).forEach((b) => (b.onclick = async () => {
    const action = b.dataset.power;
    if (action === "kill" && !(await confirmBox("Kill it?", "This ends the process at once without saving. Use Stop when you can.", "Kill"))) return;
    b.disabled = true;
    await run(() => api("POST", `/servers/${b.dataset.id}/power`, { action }));
    after && after();
  }));
}

async function createServerModal() {
  const m = modal(`<h2>Create a server</h2>
    <form id="cs">
      <label><span>Name</span><input name="name" required maxlength="60" placeholder="My survival world"></label>
      <div class="choices" role="radiogroup" aria-label="Edition">
        <label class="choice"><input type="radio" name="edition" value="java" checked><span class="tile tile-java">${icon("cube")}</span><span><b>Java Edition</b><small>Minecraft on computers</small></span></label>
        <label class="choice"><input type="radio" name="edition" value="bedrock"><span class="tile tile-bedrock">${icon("cube")}</span><span><b>Bedrock Edition</b><small>Phones, consoles and Windows</small></span></label></div>
      <div class="form-grid">
        <label id="flavor-wrap"><span>Server type</span><select name="flavor"></select></label>
        <label><span>Version</span><select name="version"><option value="latest">Latest</option></select></label>
        <label><span>Port</span><input name="port" type="number" min="1024" max="65535" placeholder="Pick for me"></label>
        <label id="mem-wrap"><span>Memory (MB)</span><input name="memory_mb" type="number" min="512" step="256" value="2048"></label>
      </div>
      <div class="note small" id="flavor-note"></div>
      <div class="note small" id="port-note"></div>
      <label class="check" id="eula-wrap"><input type="checkbox" name="accept_eula" required> <span>I accept the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft End User License Agreement (EULA)</a></span></label>
      <div class="note small" id="eula-none" style="display:none"></div>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="cs-go">Create</button></div>
    </form>`);
  const f = $("#cs", m);
  const [{ java: javaFlavors, bedrock: bedrockFlavors = [{ id: "bedrock", label: "Bedrock Dedicated Server", group: "Game servers", note: "" }] }, sys] = await Promise.all([api("GET", "/flavors"), api("GET", "/system").catch(() => ({}))]);
  const open = (sys && sys.ports) || {};
  const span = (r) => String(r).replace("-", " to ");
  let flavors = javaFlavors;
  let shownEdition = "";
  const fillFlavors = () => {
    const ed = f.edition.value;
    if (ed === shownEdition) return;
    shownEdition = ed;
    flavors = ed === "java" ? javaFlavors : bedrockFlavors;
    const groups = [...new Set(flavors.map((x) => x.group))];
    f.flavor.innerHTML = groups.map((g) => `<optgroup label="${esc(g)}">${flavors.filter((x) => x.group === g).map((x) => `<option value="${x.id}">${esc(x.label)}</option>`).join("")}</optgroup>`).join("");
    f.flavor.value = ed === "java" ? "paper" : "bedrock";
  };
  fillFlavors();
  let loadId = 0;
  const loadVersions = async () => {
    fillFlavors();
    const edition = f.edition.value;
    const fl = flavors.find((x) => x.id === f.flavor.value) || flavors[0];
    $("#flavor-wrap", m).style.display = "";
    $("#mem-wrap", m).style.display = (edition === "java" && fl.id !== "pumpkin") || fl.id === "waterdogpe" ? "" : "none";
    $("#flavor-note", m).style.display = fl.note ? "" : "none";
    $("#flavor-note", m).className = "note small" + (fl.id === "pumpkin" ? " warn" : "");
    $("#flavor-note", m).textContent = fl.note;
    $("#port-note", m).innerHTML = edition === "java"
      ? (["crossplay", "pumpkin"].includes(fl.id) ? "Java players join on the port above (TCP). Rusty Panel also gives it a Bedrock port (UDP) for Bedrock players." : "Java servers use TCP ports.") + (open.java ? ` Docker opens ports ${esc(span(open.java))} for you, so pick one in there.` : "")
      : (fl.id === "waterdogpe" ? "Players join the proxy on this UDP port, and it uses the next port for newer Bedrock versions." : "Bedrock servers use UDP ports (the port and the one after it).") + (open.bedrock ? ` Docker opens ports ${esc(span(open.bedrock))} for you, so pick one in there.` : "");
    const flavor = fl.id;
    const noEula = ["pumpkin", "betteraltay", "pocketmine", "velocity", "waterdogpe"].includes(flavor);
    $("#eula-wrap", m).style.display = noEula ? "none" : "";
    f.accept_eula.required = !noEula;
    $("#eula-none", m).style.display = noEula ? "" : "none";
    $("#eula-none", m).textContent = noEula ? `${fl.label} isn't Mojang's software, so it doesn't need the Minecraft EULA. Players still need their own copy of Minecraft to join.` : "";
    const my = ++loadId;
    f.version.innerHTML = flavor === "pumpkin" ? `<option value="latest">Latest release</option><option value="nightly">Nightly build</option>` : `<option value="latest">Latest</option>`;
    if (["custom", "bedrock", "pumpkin", "betteraltay", "pocketmine", "waterdogpe"].includes(flavor)) return;
    f.version.disabled = true;
    try {
      const v = await api("GET", "/versions/" + flavor);
      if (my === loadId) f.version.innerHTML = `<option value="latest">Latest</option>` + v.versions.slice(0, 120).map((x) => `<option>${esc(x)}</option>`).join("");
    } catch (e) { toast(e.message, true); }
    if (my === loadId) f.version.disabled = false;
  };
  $$("[name=edition]", f).forEach((x) => (x.onchange = loadVersions)); f.flavor.onchange = loadVersions;
  loadVersions();
  api("GET", "/settings").then((st) => { f.memory_mb.value = st.default_memory_mb; }).catch(() => {});
  f.onsubmit = async (e) => {
    e.preventDefault();
    const edition = f.edition.value;
    const body = { name: f.name.value, edition, flavor: f.flavor.value || (edition === "java" ? "paper" : "bedrock"), version: f.version.value,
      memory_mb: Number(f.memory_mb.value) || 2048, accept_eula: f.accept_eula.checked };
    if (f.port.value) body.port = Number(f.port.value);
    $("#cs-go", m).disabled = true;
    const s = await run(() => api("POST", "/servers", body));
    $("#cs-go", m).disabled = false;
    if (s) { closeModal(); location.hash = `#/server/${s.id}`; }
  };
}

// "Python 3.12.3", without the long label from the create window.
const langName = (s) => `${{ node: "Node.js", jar: "Java", program: "Program" }[s.flavor] || s.flavor_label}${s.version && s.version !== "latest" ? " " + s.version : ""}`;

async function createBotModal() {
  const { bot: langs, bot_examples: examples } = await api("GET", "/flavors");
  const m = modal(`<h2>Create a bot</h2>
    <form id="cb">
      <label><span>Name</span><input name="name" required maxlength="60" placeholder="My Discord bot"></label>
      <div class="form-grid">
        <label><span>Language</span><select name="lang">${langs.map((l) => `<option value="${l.id}">${esc(l.label)}</option>`).join("")}</select></label>
        <label id="cb-ver"><span>Version</span><select name="version"><option value="">Recommended</option></select></label>
      </div>
      <div class="note small" id="cb-note"></div>
      <label><span>Start with</span><select name="from"></select></label>
      <div id="cb-file" style="display:none"><input type="file" name="file" multiple><p class="muted small">A .zip of your bot's folder, or its files. Leave out node_modules, .venv and target: Rusty Panel makes them.</p></div>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="cb-go">Create</button></div>
    </form>`);
  const f = $("#cb", m);
  const showFrom = () => ($("#cb-file", m).style.display = f.from.value === "upload" ? "" : "none");
  let loadId = 0;
  const pick = async () => {
    const l = langs.find((x) => x.id === f.lang.value);
    $("#cb-note", m).textContent = l.note;
    f.from.innerHTML = (examples.includes(l.id) ? `<option value="example">A small Discord bot that works, to change</option>` : "") + `<option value="upload">My own files</option><option value="empty">An empty folder, I'll add files later</option>`;
    showFrom();
    const my = ++loadId;
    f.version.innerHTML = `<option value="">Recommended</option>`;
    $("#cb-ver", m).style.display = ["node", "go"].includes(l.id) ? "" : "none";
    if (!["node", "go"].includes(l.id)) return;
    const v = await run(() => api("GET", "/versions/" + l.id));
    if (v && my === loadId) f.version.innerHTML = v.versions.map((x, i) => `<option value="${esc(x)}">${esc(x)}${i ? "" : " (recommended)"}</option>`).join("");
  };
  f.lang.onchange = pick; f.from.onchange = showFrom; pick();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const from = f.from.value;
    if (from === "upload" && !f.file.files.length) return toast("Pick your bot's files first", true);
    $("#cb-go", m).disabled = true;
    const s = await run(() => api("POST", "/servers", { name: f.name.value, edition: "bot", flavor: f.lang.value, version: f.version.value, example: from === "example" }));
    if (s && from === "upload") await run(() => uploadBot(s, f.file.files));
    $("#cb-go", m).disabled = false;
    if (s) { closeModal(); location.hash = `#/server/${s.id}`; }
  };
}
function uploadBot(s, files) {
  const fd = new FormData();
  for (const x of files) fd.append("file", x, x.name);
  return api("POST", `/servers/${s.id}/install-upload`, fd);
}

// Template: a Velocity proxy with two Paper servers behind it, and plugins.
async function networkModal() {
  const [{ plugins }, st] = await Promise.all([api("GET", "/networks"), api("GET", "/settings").catch(() => ({ default_memory_mb: 2048 }))]);
  const where = { proxy: "proxy", lobby: "lobby", survival: "survival" };
  const m = modal(`<h2>Velocity network</h2>
    <p class="muted small">Three servers in one go: a Velocity proxy that players join, and two Paper servers behind it. Rusty Panel downloads them, connects them and adds the plugins you tick. Players start in the first Paper server and move with <span class="mono">/server name</span>.</p>
    <form id="nw">
      <div class="form-grid">
        <label><span>Proxy (Velocity)</span><input name="n0" required maxlength="60" value="Network"></label>
        <label><span>First server (Paper)</span><input name="n1" required maxlength="60" value="Lobby"></label>
        <label><span>Second server (Paper)</span><input name="n2" required maxlength="60" value="Survival"></label>
        <label><span>Paper version</span><select name="version"><option value="latest">Latest</option></select></label>
        <label><span>Memory for each Paper server (MB)</span><input name="memory_mb" type="number" min="512" max="65536" step="256" value="${st.default_memory_mb}"></label>
      </div>
      <span class="muted small">Plugins, free from Modrinth. You can add or remove any later in each server's Add-on store.</span>
      <div style="margin:6px 0 14px">${plugins.map((p) => `<label class="check"><input type="checkbox" name="pl" value="${p.id}" ${p.picked ? "checked" : ""}> <span><b>${esc(p.name)}</b> ${esc(p.what)} <span class="muted small">(${p.on.map((x) => where[x]).join(", ")})</span></span></label>`).join("")}</div>
      <label class="check"><input type="checkbox" name="start" checked> <span>Start all three when they're ready</span></label>
      <label class="check"><input type="checkbox" name="accept_eula" required> <span>I accept the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft End User License Agreement (EULA)</a></span></label>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="nw-go">Create the network</button></div>
    </form>`, { wide: true });
  const f = $("#nw", m);
  const boxes = $$("input[name=pl]", f);
  const box = (id) => boxes.find((b) => b.value === id);
  // A plugin and the one it can't work without go on and off together.
  boxes.forEach((b) => (b.onchange = () => {
    const p = plugins.find((x) => x.id === b.value);
    if (b.checked && p.needs) box(p.needs).checked = true;
    if (!b.checked) plugins.filter((x) => x.needs === p.id).forEach((x) => (box(x.id).checked = false));
  }));
  api("GET", "/versions/paper").then((v) => { f.version.innerHTML = `<option value="latest">Latest</option>` + v.versions.slice(0, 60).map((x) => `<option>${esc(x)}</option>`).join(""); }).catch((e) => toast(e.message, true));
  f.onsubmit = async (e) => {
    e.preventDefault();
    $("#nw-go", m).disabled = true;
    const r = await run(() => api("POST", "/networks", { names: [f.n0.value, f.n1.value, f.n2.value], version: f.version.value, memory_mb: Number(f.memory_mb.value) || 2048,
      plugins: boxes.filter((b) => b.checked).map((b) => b.value), start: f.start.checked, accept_eula: f.accept_eula.checked }), "Downloading three servers. Watch each one's Terminal.");
    $("#nw-go", m).disabled = false;
    if (r) { closeModal(); location.hash = `#/server/${r.servers[0].id}`; }
  };
}

// ---------- server page ----------
function joinBox(s) {
  const here = location.hostname;
  if (s.edition === "bot") return `<p>This bot's web page: <a href="http://${esc(here)}:${s.port}" target="_blank" rel="noopener" class="mono">http://${esc(here)}:${s.port}</a></p><p class="muted small">The bot gets the port in the PORT variable.${s.port_open === false ? ` <b>Port ${s.port} isn't opened by Docker for Rusty Panel</b>, so change it in Config.` : ""}</p>`;
  const lan = here && !["localhost", "127.0.0.1", "::1", "[::1]"].includes(here) ? here : "";
  const ip = lan || "your PC's IP";
  const copy = (t) => `<button type="button" class="btn-icon" data-copy="${esc(t)}" title="Copy" aria-label="Copy ${esc(t)}">${icon("copy")}</button>`;
  const javaAddr = (host) => { const t = `${host}${s.port === 25565 ? "" : ":" + s.port}`; return `<span class="mono">${esc(t)}</span>${copy(t)}`; };
  const bedAddr = (host, port, known = true) => `<span class="mono">${esc(host)}</span>${known ? copy(host) : ""}<span class="muted">port</span> <span class="mono">${port}</span>`;
  const rows = [];
  const proxy = s.flavor === "waterdogpe";
  const bedrock = (port, proto, ports = port) => rows.push({ who: "Bedrock players", where: "Play, then Servers, then Add Server", here: bedAddr("localhost", port), lan: bedAddr(ip, port, !!lan), port: ports, proto });
  if (proxy) bedrock(s.port, "UDP and TCP", `${s.port} and ${s.port + 1}`);
  if (s.edition === "java" && !proxy) rows.push({ who: "Java players", where: "Multiplayer, then Add Server", here: javaAddr("localhost"), lan: lan ? javaAddr(lan) : `<span class="mono">${ip}</span>${s.port === 25565 ? "" : ` <span class="muted">with</span> <span class="mono">:${s.port}</span>`}`, port: s.port, proto: "TCP" });
  if (s.edition === "bedrock") bedrock(s.port, "UDP and TCP");
  if (s.bedrock_port) bedrock(s.bedrock_port, "UDP");
  return `<h2>How to join</h2>
    ${rows.map((r) => `<div class="join-who"><b>${r.who}</b><span class="muted">Open ${r.where}.</span></div>
    <div class="join-grid">
      <div><span>At home</span><div class="join-addr">${r.lan}</div><small>From a PC, phone or console on your network</small></div>
      <div><span>On this computer</span><div class="join-addr">${r.here}</div><small>Only on the computer that runs Rusty Panel</small></div>
      <div><span>Friends far away</span><div class="join-addr">Your public IP</div><small>Forward port ${r.port} (${r.proto}) on your router to this PC first</small></div>
    </div>`).join("")}
    ${s.port_open === false && !(s.behind_proxy && s.behind_proxy.length) ? `<div class="note warn"><b>Port ${s.port} isn't opened by Docker for Rusty Panel</b>, so nobody can join on it yet. Change the port in Config to one in Docker's range.</div>` : ""}
    ${s.behind_proxy && s.behind_proxy.length ? `<div class="note"><b>This server is behind ${esc(s.behind_proxy.join(", "))}.</b> ${s.edition === "java" ? "Players join through the proxy, and this server turns away anyone who comes another way." : `Players should join through the proxy. The proxy checks Xbox sign-ins, so this server trusts it: anyone who can reach this server's own port could join with any name, so don't forward this port on your router.`}</div>` : ""}
    <h3>It doesn't work?</h3>
    <ul class="muted small tips">
      <li>The server must say Online first.</li>
      ${lan ? "" : `<li>To find your PC's IP, open Command Prompt on this PC, type <span class="mono">ipconfig</span>, and use the IPv4 Address.</li>`}
      <li>If Rusty Panel runs on another computer, like a CasaOS box, use its address, not localhost. Its Docker container must also publish this port.</li>
      <li>If Crafty or another server on this PC uses the same port, Minecraft can reach the wrong one: change the port in Config and restart.</li>
    </ul>`;
}
const TAB_PERM = { schedule: "schedule", backups: "backups", files: "files", config: "config", players: "players", addons: "addons", update: "update", variables: "config", setup: "update" };
const can = (perm) => isAdmin() || (state.me && (state.me.permissions || []).includes(perm));
const canTab = (k) => (k === "discord" ? isAdmin() : !TAB_PERM[k] || can(TAB_PERM[k]));
const TABS = [["terminal", "Terminal", "terminal"], ["schedule", "Schedule", "clock"], ["backups", "Backups", "archive"], ["files", "Files", "folder"], ["config", "Config", "sliders"], ["metrics", "Metrics", "chart"], ["players", "Players", "users"], ["addons", "Add-on store", "store"], ["discord", "Discord", "chat"], ["update", "Update Center", "update"]];
const BOT_TABS = [["terminal", "Terminal", "terminal"], ["variables", "Variables", "braces"], ["files", "Files", "folder"], ["setup", "Setup", "wrench"], ["schedule", "Schedule", "clock"], ["backups", "Backups", "archive"], ["config", "Config", "sliders"], ["metrics", "Metrics", "chart"]];

async function pageServer(id, tab = "terminal") {
  const s = await api("GET", "/servers/" + id);
  const bot = s.edition === "bot";
  const tabList = bot ? BOT_TABS : TABS;
  if (!tabList.some(([k]) => k === tab)) tab = "terminal";
  const sub = bot ? esc(langName(s)) : kindLine(s);
  await shell(id, `
    <div class="server-head">
      <div class="sh-id">${kindTile(s, "big")}<div><h1>${esc(s.name)}</h1><div class="sh-sub"><span id="sv-status">${badge(s.status, statusWord(s))}</span><span class="muted">${sub}</span></div></div></div>
      <div class="row" id="sv-power"></div>
    </div>
    <div class="tiles" id="sv-stats"></div>
    <div id="sv-warn"></div>
    <nav class="tabs" aria-label="${bot ? "Bot" : "Server"} pages">${tabList.filter(([k]) => canTab(k)).map(([k, label, ic]) => `<a href="#/server/${id}/${k}" ${tab === k ? `class="active" aria-current="page"` : ""}>${icon(ic)}${label}</a>`).join("")}</nav>
    <div id="tab">${loading}</div>`);
  // On a phone the tabs scroll sideways, so the open one is brought into view.
  const tabs = $(".tabs"), cur = $(".tabs a.active");
  if (cur) tabs.scrollLeft = cur.offsetLeft - tabs.offsetLeft - (tabs.clientWidth - cur.offsetWidth) / 2;
  $("#crumb").innerHTML = `<a href="#/dashboard">${bot ? "Bots" : "Servers"}</a><span>/</span><b>${esc(s.name)}</b>`;
  const tile = (ic, label, value, more = "", cls = "", title = "") => `<div class="tile-stat ${cls}" ${title ? `title="${esc(title)}"` : ""}><div class="label">${icon(ic)}${label}</div><div class="value">${value}</div>${more}</div>`;
  const refresh = async () => show(await api("GET", "/servers/" + id));
  const show = (cur) => {
    if (!$("#sv-stats")) return cur;
    paint($("#sv-status"), badge(cur.status, statusWord(cur)));
    syncNavDot(cur);
    const proxy = can("power") && (cur.proxy_servers || []).length;
    const menu = [isAdmin() ? `<button id="sv-clone">${icon("copy")}<span>Clone<small>Make a copy on a new port</small></span></button>` : "",
      proxy ? `<button data-all="start">${icon("play")}<span>Start all<small>The servers behind it, then the proxy</small></span></button><button data-all="stop">${icon("stop")}<span>Stop all<small>The proxy, then the servers behind it</small></span></button>` : ""].join("");
    const open = $("#sv-power details[open]");
    if (!open && paint($("#sv-power"), `${can("schedule") ? `<button id="sv-timer" title="Restart every 24 hours, stop in 5 minutes and more">${icon("clock")}Timers</button>` : ""}${can("power") ? powerButtons(cur) : ""}${menu ? `<details class="menu"><summary class="btn btn-icon" title="More" aria-label="More">${icon("dots")}</summary><div class="menu-pop right">${menu}</div></details>` : ""}`)) {
      $$("[data-all]").forEach((b) => (b.onclick = () => powerAll(cur, b.dataset.all, refresh)));
      if ($("#sv-clone")) $("#sv-clone").onclick = () => cloneModal(cur);
      bindPower($("#sv-power"), refresh);
      if ($("#sv-timer")) $("#sv-timer").onclick = () => timerMenu(cur, () => { if (location.hash.endsWith("/schedule")) pageServer(id, "schedule"); else toast("See all timers in the Schedule tab"); });
    }
    const on = cur.status === "running" || cur.status === "starting";
    const memMax = (cur.edition === "java" && !["pumpkin"].includes(cur.flavor)) || cur.flavor === "jar" ? cur.memory_mb : 0;
    const a = bot && !cur.port ? null : serverAddress(cur);
    const html = tile("clock", "Uptime", on ? esc(fmtUptime(cur.started_at)) : `<span class="muted">${esc(statusWord(cur))}</span>`, `<small>${on && cur.started_at ? "Since " + esc(new Date(cur.started_at * 1000).toDateString() === new Date().toDateString() ? new Date(cur.started_at * 1000).toLocaleTimeString([], { timeStyle: "short" }) : fmtDay(cur.started_at)) : "&nbsp;"}</small>`)
      + tile("cpu", "CPU", on ? cur.cpu.toFixed(1) + "%" : `<span class="muted">-</span>`, meter(on ? cur.cpu : 0))
      + tile("memory", "Memory", cur.memory_used ? `${fmtBytes(cur.memory_used)}${memMax ? ` <small>of ${fmtBytes(memMax * 1048576)}</small>` : ""}` : `<span class="muted">-</span>`, memMax ? meter((cur.memory_used / 1048576 / memMax) * 100) : "")
      + (bot ? tile("lock", "Can reach", cur.isolated ? "Its own folder" : "Every panel file", `<small>${cur.isolated ? "and the internet" : "see the warning below"}</small>`)
        : tile("users", "Players", `${cur.players.length}${cur.max_players ? ` <small>of ${cur.max_players}</small>` : ""}`, cur.max_players ? meter((cur.players.length / cur.max_players) * 100).replace("hot", "") : "", "", cur.players.join(", ")))
      + (a ? `<div class="tile-stat t-addr"><div class="label">${icon(bot ? "globe" : "join")}${bot ? "Web page" : "Address"}<button class="btn-link" id="sv-join">${bot ? "About it" : "How to join"}</button></div>
          <div class="value addr">${a.open ? `<a href="${esc(a.open)}" target="_blank" rel="noopener">${esc(a.text)}</a>` : `<span>${esc(a.text)}</span>`}${a.plain ? "" : `<button class="btn-icon" data-copy="${esc(a.text)}" title="Copy" aria-label="Copy the address">${icon("copy")}</button>`}</div><small>${esc(a.note)}</small></div>` : "");
    if (paint($("#sv-stats"), html) && $("#sv-join")) $("#sv-join").onclick = () => modal(`${bot ? "<h2>Web page</h2>" : ""}<div class="join">${joinBox(cur)}</div><div class="modal-foot"><button class="btn-primary" data-close>Close</button></div>`, { wide: !bot });
    paint($("#sv-warn"), (cur.port && cur.port_open === false && !(cur.behind_proxy && cur.behind_proxy.length) ? `<div class="note warn"><b>Port ${cur.port} isn't opened by Docker for Rusty Panel</b>, so nobody can ${bot ? "open its page" : "join"} on it yet. Change the port in Config to one in Docker's range.</div>` : "")
      + (bot && !cur.isolated ? `<div class="note warn">This computer can't keep bots in their own folder (its Linux has no Landlock), so this bot could read your servers and the panel's passwords. Only run code you trust. Only admins can change its files.</div>` : ""));
    return cur;
  };
  show(s);
  every(3000, () => refresh().catch(() => {}));
  // The dots of the others too: a network's servers start and stop together.
  every(4000, () => api("GET", "/servers").then((l) => l.forEach(syncNavDot)).catch(() => {}));
  const pages = { terminal: tabTerminal, players: tabPlayers, files: tabFiles, backups: tabBackups, addons: tabAddons, config: tabConfig, update: tabUpdate, schedule: tabSchedule, metrics: tabMetrics, discord: tabDiscord, variables: tabVariables, setup: tabSetup };
  if (bot) pages.config = tabBotConfig;
  await (canTab(tab) ? pages[tab] || tabTerminal : tabTerminal)(s);
}

// Start or stop a proxy together with the servers behind it.
async function powerAll(s, action, after) {
  const all = await api("GET", "/servers");
  const behind = s.proxy_servers.map((id) => all.find((x) => x.id === id)).filter(Boolean);
  const list = action === "start" ? [...behind, s] : [s, ...behind];
  const wanted = list.filter((x) => (action === "start" ? x.status === "stopped" : ["running", "starting"].includes(x.status)));
  if (!wanted.length) return toast(action === "start" ? "They're all on already" : "They're all off already");
  toast(`${action === "start" ? "Starting" : "Stopping"} ${wanted.map((x) => x.name).join(", ")}`);
  await Promise.all(wanted.map((x) => run(() => api("POST", `/servers/${x.id}/power`, { action }))));
  after && after();
}

function lineClass(l) {
  if (l.startsWith("[Rusty Panel]")) return "panel";
  if (l.startsWith("> ")) return "cmd";
  if (/ERROR|SEVERE|Exception/.test(l)) return "err";
  if (/WARN/.test(l)) return "warn";
  if (/joined the game|Player connected/.test(l)) return "join";
  return "";
}
const cleanLine = (l) => l.replace(/\x1b\[[0-9;]*[A-Za-z]/g, "").replace(/§./g, "");

function tabTerminal(s) {
  const bot = s.edition === "bot";
  $("#tab").innerHTML = `<div class="term"><div class="console" id="console" tabindex="0" role="log" aria-label="Console"></div><button class="btn-sm to-end" id="to-end" hidden>${icon("down")}Newest</button>
    <form class="console-input" id="cmd-form"><span class="mono" aria-hidden="true">&gt;</span><input id="cmd" aria-label="Command" placeholder="${bot ? "Type something for the bot to read, if it reads its console" : "Type a command, like say Hello or list"}" autocomplete="off" autocapitalize="none" spellcheck="false"><button class="btn-primary">Send</button></form></div>`;
  const box = $("#console"), end = $("#to-end");
  const atEnd = () => box.scrollTop + box.clientHeight >= box.scrollHeight - 30;
  const toEnd = () => { box.scrollTop = box.scrollHeight; end.hidden = true; };
  box.onscroll = () => (end.hidden = atEnd());
  end.onclick = toEnd;
  const add = (line) => {
    const follow = atEnd();
    const div = document.createElement("div");
    const l = cleanLine(line); div.className = lineClass(l); div.textContent = l;
    box.appendChild(div);
    while (box.childElementCount > 1500) box.firstChild.remove();
    if (follow) toEnd();
  };
  const none = () => { if (!box.childElementCount) box.innerHTML = `<div class="console-none">${s.status === "stopped" ? `Nothing here yet. Press Start and ${bot ? "what the bot writes" : "the server's messages"} will show up here.` : "Waiting for the first line..."}</div>`; };
  const connect = () => {
    const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/servers/${s.id}/console`);
    state.ws = ws;
    ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.t === "history") { box.innerHTML = ""; m.d.forEach(add); toEnd(); none(); }
      else if (m.t === "line") { const n = $(".console-none", box); if (n) n.remove(); add(m.d); }
      else if (m.t === "status") paint($("#sv-status"), badge(m.d, statusWord({ ...s, status: m.d })));
    };
    ws.onclose = () => { if (state.ws === ws) setTimeout(() => { if (state.ws === ws) connect(); }, 2000); };
  };
  connect();
  const hist = []; let hi = 0;
  const input = $("#cmd");
  $("#cmd-form").onsubmit = (e) => {
    e.preventDefault();
    const c = input.value.trim(); if (!c) return;
    if (state.ws && state.ws.readyState === 1) state.ws.send(c); else run(() => api("POST", `/servers/${s.id}/command`, { command: c }));
    hist.push(c); hi = hist.length; input.value = ""; toEnd();
  };
  input.onkeydown = (e) => {
    if (e.key === "ArrowUp" && hi > 0) { hi--; input.value = hist[hi]; e.preventDefault(); }
    if (e.key === "ArrowDown") { hi = Math.min(hist.length, hi + 1); input.value = hist[hi] || ""; e.preventDefault(); }
  };
  // On a phone this would open the keyboard over the console.
  if (matchMedia("(hover: hover) and (min-width: 861px)").matches) input.focus({ preventScroll: true });
}

async function tabPlayers(s) {
  if (isProxy(s)) return tabProxyPlayers(s);
  const java = s.edition === "java", bans = java || isPhp(s);
  const doAction = async (action, name) => {
    const r = await run(() => api("POST", `/servers/${s.id}/players`, { action, name }));
    if (r) toast(r.message || "Done");
    setTimeout(() => draw().catch(() => {}), 800);
  };
  const face = (n) => `<span class="who">${phIcon(n, "face")}<b>${esc(n)}</b></span>`;
  const draw = async () => {
    const [cur, known] = await Promise.all([api("GET", "/servers/" + s.id), api("GET", `/servers/${s.id}/players`)]);
    const opIds = known.op_ids || known.ops;
    const btn = (action, n, label, cls = "") => `<button class="btn-sm ${cls}" data-pa="${action}" data-n="${esc(n)}">${label}</button>`;
    const rows = (names, acts) => `<div class="p-list">${names.map((n, i) => `<div>${face(n)}<span class="row">${acts(n, i)}</span></div>`).join("")}</div>`;
    const list = (title, names, acts, none, form = "", foot = "") => `<section class="card"><div class="card-head"><h2>${title} <span class="count">${names.length || ""}</span></h2></div>${form}${names.length ? rows(names, acts) : `<p class="muted small none">${none}</p>`}${foot ? `<p class="muted small foot-note">${foot}</p>` : ""}</section>`;
    const html = `
      ${cur.status !== "running" ? `<div class="note warn">The server is ${esc(statusWord(cur).toLowerCase())}. Start it to see who's online and to use player actions.</div>` : ""}
      <section class="card"><div class="card-head"><h2>Online now <span class="count">${cur.players.length || ""}</span></h2>
        <form class="row" id="pa-form"><input name="name" placeholder="Player name" aria-label="Player name" required>
          <select name="action" aria-label="Action"><option value="whitelist">${bans ? "Add to whitelist" : "Add to allowlist"}</option><option value="op">Make op</option><option value="deop">Remove op</option><option value="kick">Kick</option>${bans ? `<option value="ban">Ban</option><option value="pardon">Unban</option>` : ""}</select>
          <button class="btn-primary">Do it</button></form></div>
        ${cur.players.length ? rows(cur.players, (n) => btn("kick", n, "Kick") + btn("op", n, "Make op") + (bans ? btn("ban", n, "Ban", "btn-red") : "")) : emptyBox("users", "Nobody is online")}
      </section>
      <div class="grid-2">
        ${list("Operators", known.ops, (n, i) => btn("deop", opIds[i], "Remove op"), "No operators yet.",
    `<form class="row" id="op-form"><input name="name" class="grow" placeholder="Player name, spaces are fine" aria-label="Player name" maxlength="32" required><button class="btn-sm btn-primary">Make op</button></form>`,
    bans ? "The server must be running to change operators." : "You can add players who are offline too. Rusty Panel keeps the list and makes them op again each time they join, so op stays even behind a WaterdogPE proxy, where Bedrock can't save it.")}
        ${list(bans ? "Whitelist" : "Allowlist", known.whitelist, (n) => btn("unwhitelist", n, "Remove"), `Nobody is on the ${bans ? "whitelist" : "allowlist"}.`)}
        ${bans ? list("Banned", known.banned, (n) => btn("pardon", n, "Unban"), "Nobody is banned.") : ""}
        ${isPhp(s) ? "" : list("Seen before", known.seen, (n) => btn("op", n, "Make op"), "Players show up here after they join once.")}
      </div>`;
    if (!paint($("#tab"), html)) return;
    $$("[data-pa]").forEach((b) => (b.onclick = () => doAction(b.dataset.pa, b.dataset.n)));
    $("#op-form").onsubmit = (e) => { e.preventDefault(); const n = e.target.name.value.trim(); e.target.reset(); document.activeElement.blur(); doAction("op", n); };
    $("#pa-form").onsubmit = (e) => { e.preventDefault(); const f = e.target, n = f.name.value.trim(); document.activeElement.blur(); doAction(f.action.value, n); f.name.value = ""; };
  };
  await draw();
  every(5000, () => { if (!document.activeElement || !document.activeElement.closest("#pa-form, #op-form")) draw().catch(() => {}); });
}

// A proxy has no op, kick or allowlist of its own: those are done on the servers behind it.
async function tabProxyPlayers(s) {
  const draw = async () => {
    const [cur, all] = await Promise.all([api("GET", "/servers/" + s.id), api("GET", "/servers")]);
    const behind = all.filter((x) => (cur.proxy_servers || []).includes(x.id));
    paint($("#tab"), `
      ${cur.status !== "running" ? `<div class="note warn">The proxy is ${esc(statusWord(cur).toLowerCase())}. Start it to see who's online.</div>` : ""}
      <section class="card"><div class="card-head"><h2>Online through the proxy <span class="count">${cur.players.length || ""}</span></h2></div>
        ${cur.players.length ? `<div class="p-list">${cur.players.map((n) => `<div><span class="who">${phIcon(n, "face")}<b>${esc(n)}</b></span></div>`).join("")}</div>` : emptyBox("users", "Nobody is online")}
      </section>
      <section class="card"><h2>Operators, kicks and whitelists</h2>
        <p class="muted">A proxy has none of its own. Do those on the Players tab of the server the player is on${behind.length ? ":" : "."}</p>
        ${behind.length ? `<div class="row">${behind.map((x) => `<a class="btn btn-sm" href="#/server/${esc(x.id)}/players">${icon("users")}${esc(x.name)}</a>`).join("")}</div>` : ""}
        <p class="muted small foot-note">Players move between servers with <span class="mono">/server name</span> in the game.${s.flavor === "waterdogpe" ? " Who can use it is set in Config." : ""}</p>
      </section>`);
  };
  await draw();
  every(5000, () => draw().catch(() => {}));
}

async function tabFiles(s, path = "") {
  const parts = path.split("/").filter(Boolean);
  const entries = await api("GET", `/servers/${s.id}/files?path=${enc(path)}`);
  const join = (n) => (path ? path + "/" : "") + n;
  const ic = (e) => (e.is_dir ? icon("folder", "ic-dir") : icon(/\.(ya?ml|json|properties|toml|conf|cfg|ini|js|ts|py|rs|go|sh|lang)$/i.test(e.name) ? "code" : /\.(zip|jar|gz|phar|mcaddon|mcpack|mcworld|xz)$/i.test(e.name) ? "archive" : "file"));
  $("#tab").innerHTML = `<section class="card flush files" id="drop">
    <div class="card-head">
      <div class="crumbs" aria-label="Folder"><a href="#" data-dir="">${icon("folder")}${parts.length ? "" : "Server folder"}</a>${parts.map((p, i) => `<span>/</span><a href="#" data-dir="${esc(parts.slice(0, i + 1).join("/"))}">${esc(p)}</a>`).join("")}</div>
      <div class="row">${entries.length > 12 ? `<label class="search">${icon("search")}<input id="f-q" type="search" placeholder="Find a file" aria-label="Find a file"></label>` : ""}<button class="btn-sm" id="f-newfile">${icon("plus")}New file</button><button class="btn-sm" id="f-newdir">${icon("plus")}New folder</button>
        <label class="btn btn-sm btn-primary" tabindex="0" role="button">${icon("upload")}Upload<input type="file" id="f-up" multiple hidden></label></div>
    </div>
    <table><thead><tr><th>Name</th><th>Size</th><th>Changed</th><th></th></tr></thead><tbody>
      ${parts.length ? `<tr><td colspan="4"><button class="file-name" data-dir="${esc(parts.slice(0, -1).join("/"))}">${icon("up")}<span>Up one folder</span></button></td></tr>` : ""}
      ${entries.map((e) => `<tr data-name="${esc(e.name.toLowerCase())}">
        <td class="c-name"><button class="file-name" data-${e.is_dir ? "dir" : "file"}="${esc(join(e.name))}">${ic(e)}<span>${esc(e.name)}</span></button></td>
        <td>${e.is_dir ? `<span class="muted">Folder</span>` : fmtBytes(e.size)}</td><td class="muted">${fmtDate(e.modified)}</td>
        <td class="actions">${e.is_dir ? "" : `<a class="btn btn-icon" title="Download" aria-label="Download ${esc(e.name)}" href="/api/servers/${s.id}/files/download?path=${enc(join(e.name))}">${icon("import")}</a>`}
          <button class="btn-icon" title="Rename" aria-label="Rename ${esc(e.name)}" data-rename="${esc(join(e.name))}">${icon("edit")}</button>
          <button class="btn-icon danger" title="Delete" aria-label="Delete ${esc(e.name)}" data-del="${esc(join(e.name))}">${icon("trash")}</button></td></tr>`).join("")}
    </tbody></table>
    ${entries.length ? "" : emptyBox("folder", "This folder is empty")}
    <div class="drop-hint">${icon("upload")}Drop files anywhere in this box to upload them to this folder</div></section>`;
  const reload = () => tabFiles(s, path);
  $$("[data-dir]").forEach((a) => (a.onclick = (e) => { e.preventDefault(); run(() => tabFiles(s, a.dataset.dir)); }));
  $$("[data-file]").forEach((a) => (a.onclick = () => editFile(s, a.dataset.file, reload)));
  if ($("#f-q")) $("#f-q").oninput = (e) => { const q = e.target.value.trim().toLowerCase(); $$("[data-name]", $("#drop")).forEach((r) => (r.hidden = !r.dataset.name.includes(q))); };
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.del + "?", "This can't be undone. Make a backup first if you're not sure.", "Delete"))) return;
    await run(() => api("POST", `/servers/${s.id}/files/delete`, { path: b.dataset.del }), "Deleted"); reload();
  }));
  $$("[data-rename]").forEach((b) => (b.onclick = async () => {
    const from = b.dataset.rename; const base = from.split("/").pop();
    const to = await promptBox("Rename", "New name", base); if (!to || to === base) return;
    await run(() => api("POST", `/servers/${s.id}/files/rename`, { from, to: join(to) }), "Renamed"); reload();
  }));
  $("#f-newdir").onclick = async () => { const n = await promptBox("New folder", "Folder name"); if (n) { await run(() => api("POST", `/servers/${s.id}/files/mkdir`, { path: join(n) })); reload(); } };
  $("#f-newfile").onclick = async () => { const n = await promptBox("New file", "File name"); if (n) { await run(() => api("PUT", `/servers/${s.id}/files/content`, { path: join(n), content: "" })); reload(); } };
  const upload = async (files) => {
    if (!files.length) return;
    const fd = new FormData(); for (const f of files) fd.append("file", f, f.name);
    toast(`Uploading ${files.length === 1 ? files[0].name : files.length + " files"}...`);
    await run(() => api("POST", `/servers/${s.id}/files/upload?path=${enc(path)}`, fd), "Uploaded"); reload();
  };
  $("#f-up").onchange = (e) => upload(e.target.files);
  const drop = $("#drop");
  drop.ondragover = (e) => { e.preventDefault(); drop.classList.add("over"); };
  drop.ondragleave = (e) => { if (!drop.contains(e.relatedTarget)) drop.classList.remove("over"); };
  drop.ondrop = (e) => { e.preventDefault(); drop.classList.remove("over"); upload(e.dataTransfer.files); };
}

async function editFile(s, path, after) {
  const r = await run(() => api("GET", `/servers/${s.id}/files/content?path=${enc(path)}`));
  if (!r) return;
  const name = path.split("/").pop();
  const m = modal(`<h2>${esc(name)}</h2><p class="muted small mono ed-path">${esc(path)}</p>
    <textarea class="editor" id="ed" spellcheck="false" aria-label="${esc(name)}"></textarea>
    <div class="modal-foot"><span class="muted small ed-state" id="ed-state">Ctrl+S saves</span><button id="ed-close">Close</button><button class="btn-primary" id="save">Save</button></div>`, { wide: true });
  m.classList.add("tall");
  const ed = $("#ed", m), note = $("#ed-state", m); ed.value = r.content;
  let saved = ed.value;
  const show = () => { note.textContent = ed.value === saved ? "Saved" : "Not saved yet"; note.classList.toggle("unsaved", ed.value !== saved); };
  const save = async () => { const now = ed.value; if (await run(async () => { await api("PUT", `/servers/${s.id}/files/content`, { path, content: now }); return true; }, "Saved")) { saved = now; show(); } after && after(); };
  ed.oninput = show;
  $("#save", m).onclick = save;
  // Closing with changes asks first, on a second press of the same button.
  let asked = false;
  const close = (e) => {
    if (ed.value === saved || asked) return closeModal();
    e.stopImmediatePropagation(); asked = true; $("#ed-close", m).textContent = "Close without saving"; $("#ed-close", m).classList.add("btn-red");
  };
  $("#ed-close", m).onclick = close;
  $(".modal-x", m).addEventListener("click", close, true);
  ed.onkeydown = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "s") { e.preventDefault(); save(); }
    if (e.key === "Tab" && !e.shiftKey) { e.preventDefault(); const p = ed.selectionStart; ed.setRangeText("    ", p, ed.selectionEnd, "end"); show(); }
  };
}

async function tabBackups(s) {
  const list = await api("GET", `/servers/${s.id}/backups`);
  const total = list.reduce((n, b) => n + b.size, 0);
  $("#tab").innerHTML = `<section class="card flush">
    <div class="card-head"><div><h2>Backups <span class="count">${list.length || ""}</span></h2><p class="muted small">Each one is a zip of the whole server folder.${list.length ? ` Together they take ${fmtBytes(total)}.` : ""}</p></div><button class="btn-primary" id="b-new">${icon("archive")}Back up now</button></div>
    ${list.length ? `<table><thead><tr><th>Made</th><th>File</th><th>Size</th><th></th></tr></thead><tbody>
      ${list.map((b) => `<tr><td class="c-name"><b>${fmtDate(b.created)}</b></td><td class="mono small muted">${esc(b.name)}</td><td>${fmtBytes(b.size)}</td>
        <td class="actions"><button class="btn-sm" data-restore="${esc(b.name)}">${icon("restart")}Restore</button>
        <a class="btn btn-icon" title="Download" aria-label="Download this backup" href="/api/servers/${s.id}/backups/${enc(b.name)}">${icon("import")}</a>
        <button class="btn-icon danger" title="Delete" aria-label="Delete this backup" data-del="${esc(b.name)}">${icon("trash")}</button></td></tr>`).join("")}
    </tbody></table>` : emptyBox("archive", "No backups yet", "Make one before you update or try something new. The Schedule tab can make them for you.")}</section>
    <section class="card"><h2>Backup settings</h2><form id="bset">
      <label><span><b>Leave these out</b></span>
        <textarea name="exclude" rows="4" class="mono" placeholder="logs&#10;cache&#10;plugins/dynmap/web">${esc((s.backup_exclude || []).join("\n"))}</textarea>
        <small>One per line: a folder like <span class="mono">logs</span>, a file, or <span class="mono">*.log</span>.</small></label>
      ${toggle("compress", "Compress backups", s.backup_compress !== false, "Smaller, but slower to make")}
      ${toggle("before", "Back up before every update in Update Center", s.backup_before_update !== false)}
      <button class="btn-primary">Save backup settings</button></form></section>`;
  $("#bset").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const r = await run(() => api("PUT", "/servers/" + s.id, { backup_exclude: f.exclude.value.split("\n").map((x) => x.trim()).filter(Boolean), backup_compress: f.compress.checked, backup_before_update: f.before.checked }), "Backup settings saved");
    if (r) Object.assign(s, r);
  };
  $("#b-new").onclick = async () => {
    const b = $("#b-new"); b.disabled = true; b.innerHTML = `<span class="spinner tiny"></span>Backing up...`;
    await run(() => api("POST", `/servers/${s.id}/backups`), "Backup made"); tabBackups(s);
  };
  $$("[data-restore]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Restore this backup?", `Everything in the server folder is replaced by ${b.dataset.restore}. Changes since then are lost. Stop the server first.`, "Restore"))) return;
    await run(() => api("POST", `/servers/${s.id}/backups/${enc(b.dataset.restore)}/restore`), "Restored");
  }));
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete this backup?", `${b.dataset.del} will be gone for good.`, "Delete"))) return;
    await run(() => api("DELETE", `/servers/${s.id}/backups/${enc(b.dataset.del)}`), "Deleted"); tabBackups(s);
  }));
}

async function tabAddons(s) {
  const java = s.edition === "java";
  const { sources } = await api("GET", `/servers/${s.id}/addons/sources`);
  if (!sources.length) {
    $("#tab").innerHTML = `<div class="card"><h2>Add-on store</h2><div class="note">${s.flavor === "pumpkin"
      ? "Pumpkin can't run Java plugins or mods from the store yet. Its own plugins go in the plugins folder in Files."
      : "This server type has no add-ons in the store."}</div></div>`;
    return;
  }
  const startOn = sessionStorage.getItem("addonView") === "installed" ? "installed" : "browse";
  $("#tab").innerHTML = `
    <div class="subtabs"><button data-view="browse" class="${startOn === "browse" ? "on" : ""}">Browse</button><button data-view="installed" class="${startOn === "installed" ? "on" : ""}">Installed <span class="count" id="inst-count"></span></button></div>
    <div class="card flush" id="view-installed" style="${startOn === "installed" ? "" : "display:none"}"><div class="card-head"><h2>Installed on this server</h2>
      ${pickFile(`Upload ${isPhp(s) ? ".phar plugin" : java ? (s.addons === "mods" ? "mod .jar / .zip" : ".jar / .zip") : ".mcaddon / .mcpack / .mcworld"}`, `id="a-up" multiple accept="${isPhp(s) ? ".phar" : java ? ".jar,.zip" : ".mcaddon,.mcpack,.mcworld,.zip"}"`, "btn-sm")}</div>
      <div id="installed">${loading}</div></div>
    <div class="card" id="view-browse" style="${startOn === "browse" ? "" : "display:none"}"><div class="card-head"><h2>Add-on store</h2>
      <form class="row" id="search" >
        <select name="source">${sources.map((x) => `<option value="${x.id}">${esc(x.label)}</option>`).join("")}</select>
        <select name="kind"></select>
        <input name="q" placeholder="Search add-ons" class="grow">
        <button class="btn-primary">Search</button></form></div>
      <div id="source-note"></div>
      <div class="grid" id="results"></div>
      <div class="row" id="more"></div></div>`;
  const f = $("#search");
  const showView = (v) => {
    sessionStorage.setItem("addonView", v);
    $$(".subtabs button").forEach((b) => b.classList.toggle("on", b.dataset.view === v));
    $("#view-installed").style.display = v === "installed" ? "" : "none";
    $("#view-browse").style.display = v === "browse" ? "" : "none";
  };
  $$(".subtabs button").forEach((b) => (b.onclick = () => showView(b.dataset.view)));
  const notes = {
    poggit: `<div class="note small">From <a href="https://poggit.pmmp.io/plugins" target="_blank" rel="noopener">Poggit</a>. Only plugins made for PocketMine API ${s.flavor === "pocketmine" ? "5, which this server runs," : "3, which BetterAltay runs,"} are shown. <b>Install</b> puts the .phar in the plugins folder; restart the server to load it.</div>`,
    cloudburst: `<div class="note small">From <a href="https://cloudburstmc.org/resources/categories/waterdogpe-plugins.32/" target="_blank" rel="noopener">CloudburstMC</a>, the WaterdogPE plugin list. <b>Open</b> takes you to its page: download the .jar there, then use <b>Upload</b> in Installed and restart the proxy.</div>`,
    vatonage: `<div class="note small">From <a href="https://vatonage.com" target="_blank" rel="noopener">Vatonage</a>. <b>Open</b> takes you to its page: download the add-on there, then use <b>Upload</b> in Installed. Some are paid Marketplace packs.</div>`,
    modrinth: s.flavor === "vanilla"
      ? `<div class="note">Vanilla servers can't run plugins. Data packs work, or switch to a Paper server for plugins.</div>`
      : `<div class="note small">From <a href="https://modrinth.com" target="_blank" rel="noopener">Modrinth</a>, matched to your server's version.</div>`,
    catalog: `<div class="note small">Add-ons from GitHub releases. Admins can add more in Panel settings. Add-ons that need experiments, like Beta APIs, only work in a world that had them turned on when it was made: make the world in Minecraft with them on and upload it in Files.</div>`,
    curseforge: `<div class="note small">From <a href="https://www.curseforge.com/minecraft${java ? "" : "-bedrock"}" target="_blank" rel="noopener">CurseForge</a>${java ? ", matched to your server's version" : ""}. Some authors only allow downloads on the CurseForge site; for those, download the file there and use Upload.${sources.find((x) => x.id === "curseforge")?.proxy ? ` Rusty Panel is using a free public proxy because no CurseForge key is set, so it can be slow, and CurseForge may refuse downloads. ${isAdmin() ? `A free key in <a href="#/settings">Panel settings</a> fixes both.` : ""}` : ""}</div>`,
  };
  const pickSource = () => {
    const src = sources.find((x) => x.id === f.source.value);
    f.kind.innerHTML = src.kinds.map((k) => `<option value="${k.id}">${esc(k.label)}</option>`).join("");
    f.kind.style.display = src.kinds.length > 1 ? "" : "none";
    f.q.placeholder = src.id === "modrinth" ? (s.addons === "mods" ? "Search mods, like Sodium or JEI" : "Search plugins, like WorldEdit or EssentialsX") : src.id === "catalog" ? "Search the catalog" : src.id === "vatonage" ? "Search Vatonage, like backpacks or create" : src.id === "cloudburst" ? "Search WaterdogPE plugins, like maintenance" : src.id === "poggit" ? "Search Poggit plugins, like EconomyAPI" : "Search CurseForge";
    $("#source-note").innerHTML = src.ready ? notes[src.id] || ""
      : `<div class="note warn">CurseForge is off. ${isAdmin() ? `Add a key or a proxy in <a href="#/settings">Panel settings</a>.` : "Ask an admin to turn it on in Panel settings."}</div>`;
    $("#results").innerHTML = src.ready ? `<div class="empty"><div class="spinner"></div></div>` : ""; $("#more").innerHTML = "";
    if (src.ready) search();
  };
  const drawInstalled = async () => {
    const r = await api("GET", `/servers/${s.id}/addons/installed`);
    $("#inst-count").textContent = r.items.length || "";
    $("#installed").innerHTML = r.items.length ? `<div class="bulk-bar">
        <label class="check"><input type="checkbox" id="sel-all"> <span>Select all</span></label>
        <span class="muted small" id="sel-count"></span>
        <button class="btn-sm btn-red" id="rm-sel" disabled>Remove selected</button></div>
      <div class="addon-list">${r.items.map((i) => `<label class="addon-row">
        <input type="checkbox" class="sel" value="${esc(i.id)}" data-name="${esc(i.name)}">
        ${i.icon ? `<img class="addon-icon" src="/api/servers/${s.id}/addons/icon/${enc(i.icon)}" alt="" data-letter="${esc((i.name || "?")[0].toUpperCase())}">` : phIcon(i.name, "addon-icon ph")}
        <div class="addon-main"><div class="addon-name">${esc(i.name)}</div>
          ${i.description ? `<div class="addon-desc">${esc(i.description)}</div>` : i.file ? `<div class="addon-desc mono">${esc(i.file)}</div>` : ""}
          <div class="addon-tags">${(i.parts || []).map((p) => `<span class="tag">${esc(p)}</span>`).join("")}${i.version ? `<span class="tag muted-tag">v${esc(i.version)}</span>` : ""}${i.size ? `<span class="tag muted-tag">${fmtBytes(i.size)}</span>` : ""}</div></div>
        <button type="button" class="btn-sm btn-quiet" data-uninstall="${esc(i.id)}" data-name="${esc(i.name)}" title="Take it off this server">Remove</button></label>`).join("")}</div>`
      : emptyBox("store", "Nothing installed yet", "Find add-ons in Browse, or upload a file.");
    $$("#installed img.addon-icon").forEach((img) => (img.onerror = () => { const d = document.createElement("div"); d.className = "addon-icon ph"; d.textContent = img.dataset.letter; img.replaceWith(d); }));
    const boxes = $$("#installed .sel");
    const sync = () => {
      const on = boxes.filter((b) => b.checked);
      if ($("#rm-sel")) { $("#rm-sel").disabled = !on.length; $("#rm-sel").textContent = on.length ? `Remove ${on.length} selected` : "Remove selected"; }
      if ($("#sel-count")) $("#sel-count").textContent = on.length ? `${on.length} of ${boxes.length} picked` : "";
      if ($("#sel-all")) { $("#sel-all").checked = on.length === boxes.length && boxes.length > 0; $("#sel-all").indeterminate = on.length > 0 && on.length < boxes.length; }
      boxes.forEach((b) => b.closest(".addon-row").classList.toggle("picked", b.checked));
    };
    boxes.forEach((b) => (b.onchange = sync));
    if ($("#sel-all")) $("#sel-all").onchange = (e) => { boxes.forEach((b) => (b.checked = e.target.checked)); sync(); };
    const removeIds = async (ids, names) => {
      const what = ids.length === 1 ? names[0] : `${ids.length} add-ons`;
      const list = ids.length > 1 ? ` (${names.slice(0, 6).join(", ")}${names.length > 6 ? ", and more" : ""})` : "";
      if (!(await confirmBox("Remove " + what + "?", "They're taken off the server" + list + ". Restart the server afterwards.", "Remove"))) return;
      await run(() => api("POST", `/servers/${s.id}/addons/remove`, { ids }), ids.length === 1 ? "Removed" : `Removed ${ids.length} add-ons`); drawInstalled();
    };
    if ($("#rm-sel")) $("#rm-sel").onclick = () => { const on = boxes.filter((b) => b.checked); removeIds(on.map((b) => b.value), on.map((b) => b.dataset.name)); };
    $$("[data-uninstall]").forEach((b) => (b.onclick = (e) => { e.preventDefault(); removeIds([b.dataset.uninstall], [b.dataset.name]); }));
  };
  let offset = 0;
  const search = async (append = false) => {
    const source = f.source.value, kind = f.kind.value;
    if (!append) offset = 0;
    const res = await run(() => api("GET", `/servers/${s.id}/addons/search?source=${source}&q=${enc(f.q.value)}&kind=${kind}&offset=${offset}`));
    if (!$("#results")) return;
    if (!res) { if (!append) $("#results").innerHTML = emptyBox("warn", "The search didn't work", "Try again in a moment, or pick another place to search."); return; }
    const html = res.items.map((i) => `<div class="store-item">
        ${i.icon ? `<img src="${esc(i.icon)}" alt="" loading="lazy" referrerpolicy="no-referrer">` : phIcon(i.title, "ph")}
        <div class="body"><div class="title"><a href="${esc(i.url)}" target="_blank" rel="noopener">${esc(i.title)}</a></div>
          <div class="muted small">by ${esc(i.author)}${i.downloads ? " &middot; " + Number(i.downloads).toLocaleString() + " downloads" : ""}</div>
          <div class="desc">${esc(i.description)}</div>
          <div class="foot"><span class="badge">${esc(sources.find((x) => x.id === source).label)}</span>${i.external ? `<a class="btn btn-sm btn-primary" href="${esc(i.url)}" target="_blank" rel="noopener">Open${icon("external")}</a>` : `<button class="btn-sm btn-primary" data-inst="${esc(i.id)}">Install</button>`}</div></div></div>`).join("");
    if (append) $("#results").insertAdjacentHTML("beforeend", html); else $("#results").innerHTML = html || emptyBox("search", "Nothing found", "Try another word, or pick another place to search.");
    offset += res.items.length;
    $("#more").innerHTML = res.total > offset && res.items.length ? `<button id="more-btn">Load more</button>` : "";
    if ($("#more-btn")) $("#more-btn").onclick = () => search(true);
    $$("[data-inst]").forEach((b) => (b.onclick = async () => {
      b.disabled = true; b.textContent = "Installing...";
      const r = await run(() => api("POST", `/servers/${s.id}/addons/install`, { id: b.dataset.inst, kind, source: source === "catalog" ? "" : source }));
      if (r) { toast("Installed " + r.installed.join(", ") + ". " + (r.hint || "Restart the server to load it.")); b.textContent = "Installed"; drawInstalled(); }
      else { b.disabled = false; b.textContent = "Install"; }
    }));
  };
  f.onsubmit = (e) => { e.preventDefault(); search(); };
  f.source.onchange = pickSource;
  f.kind.onchange = () => search();
  $("#a-up").onchange = async (e) => {
    const fd = new FormData(); for (const x of e.target.files) fd.append("file", x, x.name);
    const r = await run(() => api("POST", `/servers/${s.id}/addons/upload`, fd));
    if (r) { toast("Installed " + r.installed.join(", ") + ". " + (r.hint || "Restart the server to load it.")); showView("installed"); }
    e.target.value = ""; drawInstalled();
  };
  drawInstalled().catch((e) => toast(e.message, true));
  pickSource();
}

async function tabUpdate(s) {
  const java = s.edition === "java";
  const canDownload = s.flavor !== "custom";
  let versions = [];
  if (s.flavor === "pumpkin") versions = ["nightly"];
  else if (java && canDownload) { try { versions = (await api("GET", "/versions/" + s.flavor)).versions; } catch (e) { toast(e.message, true); } }
  $("#tab").innerHTML = `
    <section class="card now-card">${kindTile(s, "big")}<div><span class="muted small">Installed now</span><div class="big">${esc(s.flavor_label)} ${esc(s.flavor === "custom" ? "" : s.version)}</div><span class="muted small">${s.flavor === "custom" ? "Your own jar" : esc(EDITION_WORD[s.edition] || s.edition) + " Edition"}</span></div></section>
    <div class="grid-2">${canDownload ? `<section class="card"><h2>${s.flavor === "waterdogpe" ? "Get the newest WaterdogPE" : isPhp(s) ? `Get the newest ${esc(s.flavor_label)}` : java ? "Change version" : "Get the newest Bedrock server"}</h2>
      <p class="muted">Rusty Panel downloads the server for you. Worlds and settings stay. Stop the server and make a backup first.${java ? " Going back to an older version can break a world." : ""}</p>
      <div class="row">${versions.length ? `<select id="upd-v" aria-label="Version"><option value="latest">Latest</option>${versions.slice(0, 120).map((v) => `<option ${v === s.version ? "selected" : ""}>${esc(v)}</option>`).join("")}</select>` : ""}
      <button class="btn-primary" id="upd">${icon("import")}${java ? "Install this version" : "Download and install latest"}</button></div></section>` : ""}
    ${isPhp(s) ? "" : `<section class="card"><h2>Upload server files yourself</h2>
      <p class="muted">${java
        ? (s.flavor === "pumpkin" ? "Pumpkin is a program, not a jar, so it can only be installed with the button above." : "Upload a server .jar you trust. It's saved as server.jar.")
        : `If the download doesn't work, get the <b>Ubuntu (Linux)</b> server zip from <a href="https://www.minecraft.net/en-us/download/server/bedrock" target="_blank" rel="noopener">minecraft.net</a> and upload it here. Your worlds, server.properties, allowlist and permissions are kept.`}</p>
      <div class="row">${pickFile(`Choose ${java ? ".jar" : ".zip"} file`, `id="upd-file" accept="${java ? ".jar" : ".zip"}"`, "")}
      <span class="muted small" id="upd-msg"></span></div></section>`}</div>`;
  if ($("#upd")) $("#upd").onclick = async () => {
    const v = $("#upd-v") ? $("#upd-v").value : "latest";
    const num = (x) => String(x).split(".").map((n) => parseInt(n, 10) || 0);
    const older = (a, b) => { const x = num(a), y = num(b); for (let i = 0; i < Math.max(x.length, y.length); i++) { if ((x[i] || 0) !== (y[i] || 0)) return (x[i] || 0) < (y[i] || 0); } return false; };
    const down = java && v !== "latest" && s.version && older(v, s.version);
    const crossNote = s.flavor === "crossplay" && v === "latest" ? " Rusty Panel also gets the newest Geyser, Floodgate, ViaVersion and ViaBackwards." : "";
    if (!(await confirmBox("Install " + (v === "latest" ? "the latest version" : v) + "?", down
      ? `${v} is older than ${s.version}. Minecraft can't open a world made in a newer version, so the world may not load or may break. Back it up first, or make a new server.`
      : "The server software is replaced. Worlds and settings stay." + crossNote, "Install", down))) return;
    if (await run(() => api("POST", `/servers/${s.id}/reinstall`, { version: v }), "Installing. Watch the Terminal tab.")) location.hash = `#/server/${s.id}/terminal`;
  };
  if ($("#upd-file")) $("#upd-file").onchange = async (e) => {
    const file = e.target.files[0]; if (!file) return;
    const fd = new FormData(); fd.append("file", file, file.name);
    $("#upd-msg").innerHTML = `<span class="spinner tiny"></span> Uploading ${esc(file.name)}...`;
    const r = await run(() => api("POST", `/servers/${s.id}/install-upload`, fd), "Server files installed");
    if ($("#upd-msg")) $("#upd-msg").textContent = "";
    if (r) pageServer(s.id, "update");
  };
}

async function tabConfig(s) {
  const java = s.edition === "java", jvm = java && s.flavor !== "pumpkin";
  const props = (await api("GET", `/servers/${s.id}/properties`)).properties;
  const usesProps = !["pumpkin", "velocity", "waterdogpe"].includes(s.flavor);
  const behind = s.behind_proxy && s.behind_proxy.length;
  const portWarn = s.port_open === false && !behind ? `<div class="note warn">Port ${s.port} is outside the ports Docker opens for Rusty Panel, so players can't reach it. Pick a port in the range shown when you make a server${s.flavor === "waterdogpe" ? " (the Bedrock range)" : ""}, or open this port in Docker.</div>` : "";
  const wait = (id, title) => `<section class="card" id="${id}"><h2>${title}</h2>${loading}</section>`;
  $("#tab").innerHTML = `
    ${s.flavor === "waterdogpe" ? wait("wd-settings", "WaterdogPE settings") + wait("proxy-opts", "Servers behind this proxy") + wait("wd-plugins", "Plugins") : ""}
    ${s.flavor === "velocity" ? wait("proxy-opts", "Servers behind this proxy") : ""}
    <form id="cfg" class="card">
      <div class="card-head"><h2>Server settings</h2><span class="muted small mono folder-note" title="Where this server's files are">data/servers/${esc(s.id)}</span></div>
      ${portWarn}
      <fieldset><legend>General</legend><div class="form-grid">
        ${field("name", "Name", "", s.name, 'maxlength="60"')}
        ${field("port", "Port", s.flavor === "waterdogpe" ? "UDP and TCP, players join here. The next port is used by newer Bedrock." : java ? "TCP" : "UDP and TCP. The next port is used for IPv6.", s.port, 'type="number" min="1024" max="65535"')}
        ${s.bedrock_port || ["crossplay", "pumpkin"].includes(s.flavor) ? field("bedrock_port", "Bedrock port", "UDP, for Bedrock players", s.bedrock_port, 'type="number" min="1024" max="65535"') : ""}
        ${java ? "" : field("public_ip", "Public address", "Only if players far away can't join: your PC's IP as others reach it. Leave empty for most setups.", s.public_ip || "", 'placeholder="192.168.1.20" class="mono"')}
        ${jvm ? field("memory_mb", "Memory (MB)", "1024 MB is 1 GB", s.memory_mb, 'type="number" min="512" step="256"') : ""}
      </div></fieldset>
      ${jvm ? `<fieldset><legend>Java</legend><div class="form-grid"><label><span><b>Java version</b></span>
        <select name="java_version">
          <option value="auto">Auto${s.java_auto ? " (Java " + s.java_auto + ")" : " (the panel's Java)"}</option>
          ${[25, 21, 17, 11, 8].map((v) => `<option value="${v}">Java ${v}${s.java_system === v ? " (comes with the panel)" : ""}</option>`).join("")}
          <option value="system">The panel's own Java${s.java_system ? " (Java " + s.java_system + ")" : ""}</option>
        </select><small>Auto picks the Java this Minecraft version needs and downloads it the first time.</small></label>
        ${field("java_args", "Extra Java arguments", "Leave empty if you're not sure", s.java_args, 'placeholder="-XX:+UseG1GC" class="mono"')}</div></fieldset>` : ""}
      <fieldset><legend>Starting and stopping</legend>
      ${toggle("auto_start", "Start with the panel", s.auto_start, "The server starts by itself when Rusty Panel starts")}
      ${toggle("crash_detection", "Restart it when it crashes", s.crash_detection)}
      <div class="form-grid">
        ${field("autostart_delay", "Autostart delay", "Seconds to wait when starting with the panel", s.autostart_delay, 'type="number" min="0" max="3600"')}
        ${field("shutdown_timeout", "Shutdown timeout", "Seconds to wait after the stop command before the process is ended", s.shutdown_timeout, 'type="number" min="5" max="3600"')}
        ${field("stop_command", "Stop command", "Typed into the console to stop the server", s.stop_command, 'class="mono"')}
        ${field("ignored_exit_codes", "Exit codes that aren't a crash", "With commas between them", s.ignored_exit_codes, 'class="mono"')}
      </div>
      ${field("exec_command", "Start command", "What is started. Leave empty to use Rusty Panel's command, shown in grey.", s.exec_command, `placeholder="${esc(s.default_command || "")}" class="mono" ${isAdmin() ? "" : "disabled title='Only admins can change this'"}`)}
      </fieldset>
      <fieldset><legend>Other</legend>
      ${toggle("count_players", "Count its players in the dashboard total", s.count_players)}
      ${toggle("show_on_status", "Show it on the public status page", s.show_on_status, "Anyone can open that page without signing in")}
      <div class="form-grid">${field("log_days", "Remove old logs after", "Days to keep files in logs/. 0 keeps them.", s.log_days, 'type="number" min="0" max="3650"')}</div></fieldset>
      <div class="save-bar"><button class="btn-primary">Save</button><span class="muted small save-note">Changes apply at the next start. <a href="#/status">Open the status page</a></span></div>
    </form>
    ${s.flavor === "bedrock" ? wait("world-opts", "World options") : ""}
    ${usesProps ? `<section class="card flush"><div class="card-head"><div><h2>server.properties</h2><p class="muted small">Minecraft's own settings. Restart the server to use changes.</p></div><div class="row">${props.length > 8 ? `<label class="search">${icon("search")}<input id="p-q" type="search" placeholder="Find a setting" aria-label="Find a setting"></label>` : ""}<button class="btn-sm" id="p-add">${icon("plus")}Add setting</button><button class="btn-primary btn-sm" id="p-save">Save</button></div></div>
      ${props.length ? "" : `<p class="muted small none">The server writes this file the first time it starts.</p>`}
      <table class="props"><tbody id="props">${props.map(([k, v]) => propRow(k, v)).join("")}</tbody></table></section>`
      : s.flavor === "waterdogpe" ? wait("wd-file", "Settings file (config.yml)")
      : `<section class="card"><h2>Settings file</h2><p class="muted">${s.flavor === "pumpkin" ? "Pumpkin keeps its settings in pumpkin.toml" : "Velocity keeps its settings in velocity.toml"}. Open it in <a href="#/server/${s.id}/files">Files</a> to change it. Rusty Panel sets the port for you${s.flavor === "velocity" ? ", and the servers behind the proxy when you pick them above" : ""}.</p></section>`}
    ${isAdmin() ? dangerCard("server", "Deletes the server and its files. Backups are kept unless you tick the box.") : ""}`;
  if (s.flavor === "bedrock") drawWorldOptions(s);
  if (s.flavor === "velocity") drawProxyOptions(s);
  if (s.flavor === "waterdogpe") { drawWaterdogSettings(s); drawProxyOptions(s); drawProxyPlugins(s); drawWaterdogFile(s); }
  if ($("#cfg").java_version) $("#cfg").java_version.value = s.java_version || "auto";
  watchForm($("#cfg"));
  $("#cfg").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const num = (n) => Number(f[n].value) || 0;
    const body = {
      name: f.elements.name.value, port: num("port"), stop_command: f.stop_command.value,
      autostart_delay: num("autostart_delay"), shutdown_timeout: num("shutdown_timeout") || 60,
      ignored_exit_codes: f.ignored_exit_codes.value, log_days: num("log_days"),
      auto_start: f.auto_start.checked, crash_detection: f.crash_detection.checked,
      count_players: f.count_players.checked, show_on_status: f.show_on_status.checked,
    };
    if (isAdmin()) body.exec_command = f.exec_command.value;
    if (f.public_ip) body.public_ip = f.public_ip.value;
    if (f.bedrock_port) body.bedrock_port = num("bedrock_port");
    if (f.java_version) body.java_version = f.java_version.value;
    if (f.memory_mb) { body.memory_mb = num("memory_mb"); body.java_args = f.java_args.value; }
    if (await run(() => api("PUT", "/servers/" + s.id, body), "Saved")) pageServer(s.id, "config");
  };
  const bindRows = () => $$("[data-prm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
  bindRows();
  if ($("#p-q")) $("#p-q").oninput = (e) => { const q = e.target.value.trim().toLowerCase(); $$("#props tr").forEach((r) => (r.hidden = !$(".k", r).value.toLowerCase().includes(q))); };
  if ($("#p-add")) $("#p-add").onclick = () => { $("#props").insertAdjacentHTML("afterbegin", propRow("", "")); bindRows(); $("#props .k").focus(); };
  if ($("#p-save")) $("#p-save").onclick = async () => {
    const pairs = $$("#props tr").map((tr) => [$("input.k", tr).value.trim(), $(".v", tr).value]).filter(([k]) => k);
    await run(() => api("PUT", `/servers/${s.id}/properties`, { properties: pairs }), "Saved. Restart the server to use the new settings.");
  };
  if ($("#del")) $("#del").onclick = async () => {
    if (!(await confirmBox("Delete " + s.name + "?", "The server and all its files will be deleted. This can't be undone.", "Delete"))) return;
    if (await run(() => api("DELETE", `/servers/${s.id}?delete_backups=${$("#del-b").checked}`), "Server deleted")) location.hash = "#/dashboard";
  };
}

// ---------- bots: variables, setup, config ----------
async function tabVariables(s) {
  const { variables } = await api("GET", `/servers/${s.id}/variables`);
  const row = (v) => `<tr data-old="${esc(v.name)}" data-secret="${v.secret ? 1 : ""}"><td><input class="k mono" value="${esc(v.name)}" placeholder="DISCORD_TOKEN" aria-label="Name" autocomplete="off"></td>
    <td><input class="v mono" type="${v.secret ? "password" : "text"}" value="${esc(v.value)}" aria-label="Value" placeholder="${v.secret && v.set ? "Saved and hidden. Type a new one to change it." : v.secret ? "Paste it here" : ""}" autocomplete="new-password"></td>
    <td class="c-sec">${yesNo('class="s"', v.secret, "Secret")}</td>
    <td class="actions"><button type="button" class="btn-icon danger" data-vrm title="Remove" aria-label="Remove">${icon("x")}</button></td></tr>`;
  $("#tab").innerHTML = `<section class="card flush"><div class="card-head"><div><h2>Variables</h2><p class="muted small">Settings your bot reads from its environment, like its token.</p></div><div class="row"><button class="btn-sm" id="v-add">${icon("plus")}Add variable</button><button class="btn-primary btn-sm" id="v-save">Save</button></div></div>
    <table class="props vars"><tbody id="vars">${variables.map(row).join("")}</tbody></table>
    ${variables.length ? "" : `<div id="v-none">${emptyBox("braces", "No variables yet", "A Discord bot needs its token here, with the name DISCORD_TOKEN.")}</div>`}
    <p class="muted small foot-note">A secret is never shown again, is hidden in the Terminal, and isn't in the bot's files or backups. Anyone who may change this bot's files could still make the bot show it.</p></section>
    <section class="card"><h2>Use one in your code</h2><div class="kv"><div><span>Python</span><code>os.environ["DISCORD_TOKEN"]</code></div><div><span>Node.js</span><code>process.env.DISCORD_TOKEN</code></div><div><span>Rust</span><code>std::env::var("DISCORD_TOKEN")</code></div></div></section>`;
  const bind = () => {
    $$("[data-vrm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
    $$("#vars .s").forEach((c) => (c.onchange = () => ($("input.v", c.closest("tr")).type = c.checked ? "password" : "text")));
  };
  bind();
  $("#v-add").onclick = () => { if ($("#v-none")) $("#v-none").remove(); $("#vars").insertAdjacentHTML("beforeend", row({ name: "", value: "", secret: true, set: false })); bind(); $("#vars tr:last-child .k").focus(); };
  $("#v-save").onclick = async () => {
    const list = $$("#vars tr").map((tr) => {
      const name = $("input.k", tr).value.trim(), value = $("input.v", tr).value;
      const v = { name, secret: $("input.s", tr).checked };
      // An untouched secret isn't sent, so its saved value stays.
      if (value || !tr.dataset.secret || tr.dataset.old !== name) v.value = value;
      return v;
    }).filter((v) => v.name);
    if (await run(() => api("PUT", `/servers/${s.id}/variables`, { variables: list }), "Saved. Restart the bot to use them.")) tabVariables(s);
  };
}

async function tabSetup(s) {
  const picks = ["node", "go"].includes(s.flavor);
  const versions = picks ? ((await run(() => api("GET", "/versions/" + s.flavor))) || { versions: [] }).versions : [];
  const again = { python: "Rusty Panel installs requirements.txt when it changes. This does it again from nothing.", node: "Rusty Panel installs package.json when it changes. This does it again, and changes the Node.js version if you pick another.",
    rust: "Rusty Panel builds the bot at every start. This gets the newest stable Rust first.", go: "Rusty Panel builds the bot at every start. This gets its libraries again, and changes the Go version if you pick another." }[s.flavor];
  $("#tab").innerHTML = `<div class="grid-2"><section class="card"><h2>Upload your bot</h2>
      <p class="muted">Pick a .zip of your bot's folder, or its files. Files with the same name are replaced; the others stay, like your bot's database. Leave out node_modules, .venv and target: Rusty Panel makes them.</p>
      ${pickFile("Choose files", `id="bot-up" multiple`)}</section>
    ${again ? `<section class="card"><h2>Set up again</h2><p class="muted">${again}</p>
      <div class="row">${versions.length ? `<select id="bot-v" aria-label="Version">${(versions.includes(s.version) || !s.version ? versions : [s.version, ...versions]).map((v) => `<option ${v === s.version ? "selected" : ""}>${esc(v)}</option>`).join("")}</select>` : ""}
      <button id="bot-again">${icon("update")}Set up again</button></div></section>` : ""}</div>`;
  const go = () => (location.hash = `#/server/${s.id}/terminal`);
  $("#bot-up").onchange = async (e) => { if (e.target.files.length && (await run(() => uploadBot(s, e.target.files), "Uploaded. Watch the Terminal."))) go(); };
  if ($("#bot-again")) $("#bot-again").onclick = async () => { if (await run(() => api("POST", `/servers/${s.id}/reinstall`, { version: $("#bot-v") ? $("#bot-v").value : "" }), "Setting it up. Watch the Terminal.")) go(); };
}

async function tabBotConfig(s) {
  const sys = await api("GET", "/system").catch(() => ({ ports: {} }));
  const jar = s.flavor === "jar";
  $("#tab").innerHTML = `<form id="bcfg" class="card"><div class="card-head"><h2>Bot settings</h2><span class="muted small mono folder-note" title="Where this bot's files are">data/servers/${esc(s.id)}</span></div>
    <fieldset><legend>General</legend><div class="form-grid">
      ${field("name", "Name", "", s.name, 'maxlength="60"')}
      ${field("bot_main", "Main file", "The file that starts. Leave empty to let Rusty Panel find it.", s.bot_main, 'class="mono" placeholder="Found for you"')}
      ${field("port", "Web page port", `Only for a bot with a web page. It gets the number in the PORT variable.${sys.ports.extra ? " Docker opens " + sys.ports.extra.replace("-", " to ") + "." : ""}`, s.port || "", 'type="number" min="1024" max="65535" placeholder="None"')}
      ${jar ? field("memory_mb", "Memory (MB)", "", s.memory_mb, 'type="number" min="64" step="64"') + field("java_args", "Extra Java arguments", "", s.java_args, 'class="mono"') : ""}
    ${jar ? `<label><span><b>Java version</b></span><select name="java_version"><option value="auto">The panel's own Java${s.java_system ? " (Java " + s.java_system + ")" : ""}</option>${[25, 21, 17, 11, 8].map((v) => `<option value="${v}">Java ${v}</option>`).join("")}</select></label>` : ""}</div></fieldset>
    <fieldset><legend>Starting and stopping</legend>
    ${toggle("auto_start", "Start with the panel", s.auto_start, "The bot starts by itself when Rusty Panel starts")}
    ${toggle("crash_detection", "Restart it when it crashes", s.crash_detection)}
    <div class="form-grid">
      ${field("autostart_delay", "Autostart delay", "Seconds to wait when starting with the panel", s.autostart_delay, 'type="number" min="0" max="3600"')}
      ${field("shutdown_timeout", "Shutdown timeout", "Seconds before a bot that doesn't stop is ended", s.shutdown_timeout, 'type="number" min="5" max="3600"')}
      ${field("stop_command", "Stop with", "^C sends Ctrl+C, which bots understand. Or write a word that the bot reads from its console.", s.stop_command, 'class="mono"')}
      ${field("ignored_exit_codes", "Exit codes that aren't a crash", "With commas between them", s.ignored_exit_codes, 'class="mono"')}
    </div>
    ${field("exec_command", "Start command", "Only if the main file isn't enough. Leave empty for Rusty Panel's own.", s.exec_command, `class="mono" ${isAdmin() ? "" : "disabled title='Only admins can change this'"}`)}</fieldset>
    <fieldset><legend>Other</legend>${toggle("show_on_status", "Show it on the public status page", s.show_on_status, "Anyone can open that page without signing in")}</fieldset>
    <div class="save-bar"><button class="btn-primary">Save</button><span class="muted small save-note">Changes apply at the next start.</span></div></form>
    ${isAdmin() ? dangerCard("bot", "Deletes the bot, its files and its variables. Backups are kept unless you tick the box.") : ""}`;
  const f = $("#bcfg");
  if (f.java_version) f.java_version.value = s.java_version || "auto";
  watchForm(f);
  f.onsubmit = async (e) => {
    e.preventDefault();
    const num = (n) => Number(f[n].value) || 0;
    const body = { name: f.name.value, bot_main: f.bot_main.value, port: num("port"), stop_command: f.stop_command.value, autostart_delay: num("autostart_delay"), shutdown_timeout: num("shutdown_timeout") || 20,
      ignored_exit_codes: f.ignored_exit_codes.value, auto_start: f.auto_start.checked, crash_detection: f.crash_detection.checked, show_on_status: f.show_on_status.checked };
    if (isAdmin()) body.exec_command = f.exec_command.value;
    if (jar) Object.assign(body, { memory_mb: num("memory_mb"), java_args: f.java_args.value, java_version: f.java_version.value });
    if (await run(() => api("PUT", "/servers/" + s.id, body), "Saved")) pageServer(s.id, "config");
  };
  if ($("#del")) $("#del").onclick = async () => {
    if (!(await confirmBox("Delete " + s.name + "?", "The bot and all its files will be deleted. This can't be undone.", "Delete"))) return;
    if (await run(() => api("DELETE", `/servers/${s.id}?delete_backups=${$("#del-b").checked}`), "Bot deleted")) location.hash = "#/dashboard";
  };
}

// ---------- Discord link ----------
async function tabDiscord(s) {
  let last = "";
  const draw = async (force) => {
    const d = await api("GET", "/discord");
    // Redraw only when something changed, so a half-filled form isn't lost.
    const now = JSON.stringify(d);
    if (now === last && !force) return;
    last = now;
    const l = s.discord;
    const bedrockChat = s.edition === "bedrock" && s.flavor === "bedrock";
    const proxy = ["velocity", "waterdogpe"].includes(s.flavor);
    const linked = d.guilds.some((g) => g.channels.length);
    const tokenForm = `<form class="row" id="dc-token"><input name="token" type="password" autocomplete="off" placeholder="Paste the bot token" class="grow" required><button class="btn-primary">Save token</button></form>`;
    const steps = `<ol class="small" style="margin:8px 0 12px;padding-left:20px;line-height:1.7">
        <li>Open the <a href="https://discord.com/developers/applications" target="_blank" rel="noopener">Discord Developer Portal</a> and press <b>New Application</b>. Its name is what people see.</li>
        <li>Open <b>Bot</b> on the left and turn on <b>Message Content Intent</b>, so chat can go from Discord to the game.</li>
        <li>On the same page press <b>Reset Token</b>, copy the token and paste it here.</li></ol>`;
    const word = { on: `Signed in as <b>${esc(d.bot_name)}</b>`, connecting: `Connecting to Discord...${d.error ? ` <span class="muted">(${esc(d.error)})</span>` : ""}`, error: esc(d.error), off: "" }[d.state] || "";
    $("#tab").innerHTML = `<div class="card"><h2>Your Discord bot</h2>
        ${d.token_set
          ? `<p class="small ${d.state === "error" ? "st-stopped" : ""}" style="margin:0 0 10px">${word}</p>
             <div class="row"><button class="btn-sm" id="dc-again">Try again</button>${d.invite ? `<a class="btn btn-sm ${linked ? "" : "btn-primary"}" href="${esc(d.invite)}" target="_blank" rel="noopener">Add the bot to your Discord server${icon("external")}</a>` : ""}<button class="btn-sm" id="dc-new">Use another token</button><button class="btn-sm btn-red" id="dc-rm">Remove</button></div>
             <div id="dc-newform" style="display:none;margin-top:12px">${steps}${tokenForm}</div>`
          : `<p class="muted small" style="margin:0">Link this server with your own Discord: chat goes both ways, and Discord shows who joins and when the server starts, stops or crashes. The panel talks to Discord itself; nothing else is needed. One bot works for all your servers.</p>${steps}${tokenForm}`}
        </div>
      ${d.token_set && d.state !== "error" ? `<div class="card"><h2>Link ${esc(s.name)} to a channel</h2>
        ${linked ? `<form id="dc-link"><label><span>Channel</span><select name="channel" required>${l && !d.guilds.some((g) => g.channels.some((c) => c.id === l.channel_id)) ? `<option value="">${esc(l.channel_name)} (the bot can't see it now)</option>` : ""}
            ${d.guilds.map((g) => `<optgroup label="${esc(g.name)}">${g.channels.map((c) => `<option value="${esc(c.id)}" ${l && l.channel_id === c.id ? "selected" : ""}>#${esc(c.name)}</option>`).join("")}</optgroup>`).join("")}</select></label>
          ${proxy ? "" : [["chat_to_discord", bedrockChat ? "Show game chat in Discord (Mojang's Bedrock server doesn't tell the panel what players write, so nothing comes through)" : "Show game chat in Discord", !bedrockChat], ["chat_to_game", "Show Discord messages in the game", true]].map(([k, t, on]) => `<label class="switch-row"><input type="checkbox" name="${k}" ${(l ? l[k] : on) && !(bedrockChat && k === "chat_to_discord") ? "checked" : ""} ${bedrockChat && k === "chat_to_discord" ? "disabled" : ""}><span class="switch"></span>${t}</label>`).join("")}
          ${[["joins", "Say when players join and leave"], ["status", "Say when the server starts, stops or crashes"]].map(([k, t]) => `<label class="switch-row"><input type="checkbox" name="${k}" ${!l || l[k] ? "checked" : ""}><span class="switch"></span>${t}</label>`).join("")}
          ${proxy ? `<p class="muted small">Link the servers behind the proxy for chat. The proxy itself has none.</p>` : `<p class="muted small">In the channel, <span class="mono">!status</span> shows if the server is on and who's playing. Several servers can share a channel.</p>`}
          <div class="row"><button class="btn-primary">${l ? "Save" : "Link"}</button>${l ? `<button type="button" id="dc-test">Send a test message</button><button type="button" class="btn-red" id="dc-un">Unlink</button>` : ""}</div>
          ${l && d.failed[l.channel_id] ? `<div class="note warn small" style="margin:12px 0 0">${esc(d.failed[l.channel_id])}</div>` : ""}</form>`
          : `<p class="muted small" style="margin:0">${d.state === "on" ? "The bot isn't in a Discord server yet. Press <b>Add the bot to your Discord server</b> above, pick your server, and its channels show up here." : "Waiting for Discord..."}</p>`}</div>` : ""}`;
    const save = async (body, ok) => { if (await run(() => api("PUT", "/discord", body), ok)) setTimeout(() => draw(true), 1200); };
    if ($("#dc-token")) $("#dc-token").onsubmit = (e) => { e.preventDefault(); save({ token: e.target.token.value.trim() }, "Token saved"); };
    if ($("#dc-again")) $("#dc-again").onclick = () => save({}, "Trying again");
    if ($("#dc-new")) $("#dc-new").onclick = () => ($("#dc-newform").style.display = "");
    if ($("#dc-rm")) $("#dc-rm").onclick = async () => { if (await confirmBox("Remove the Discord bot?", "All servers stop talking to Discord. Their links are kept for when you add a token again.", "Remove")) save({ token: "" }, "Removed"); };
    if ($("#dc-link")) $("#dc-link").onsubmit = async (e) => {
      e.preventDefault();
      const f = e.target, on = (k) => (f[k] ? f[k].checked : false);
      const r = await run(() => api("PUT", `/servers/${s.id}/discord`, { channel_id: f.channel.value, chat_to_discord: on("chat_to_discord"), chat_to_game: on("chat_to_game"), joins: on("joins"), status: on("status") }), "Linked");
      if (r) { s.discord = r; draw(true); }
    };
    if ($("#dc-test")) $("#dc-test").onclick = async () => { await run(() => api("POST", `/servers/${s.id}/discord/test`), "Sent. Look in your Discord channel."); draw(); };
    if ($("#dc-un")) $("#dc-un").onclick = async () => { if (await run(() => api("DELETE", `/servers/${s.id}/discord`), "Unlinked")) { s.discord = null; draw(true); } };
  };
  await draw();
  every(3000, () => { if (!document.activeElement || !document.activeElement.closest("#dc-token, #dc-link")) draw().catch(() => {}); });
}

// ---------- schedules ----------
const ACTIONS = { restart: "Restart", start: "Start", stop: "Stop", command: "Send command", backup: "Back up" };
const unitWord = (n, u) => `${n} ${n === 1 ? u.replace(/s$/, "") : u}`;
const fmtEvery = (j) => (j.once ? "One time" : `Every ${unitWord(j.every, j.unit)}`);
const PRESETS = [
  { label: "Restart every 24 hours", name: "Daily restart", action: "restart", every: 24, unit: "hours", warn: true },
  { label: "Restart every 12 hours", name: "Restart every 12 hours", action: "restart", every: 12, unit: "hours", warn: true },
  { label: "Back up every day", name: "Daily backup", action: "backup", every: 1, unit: "days" },
  { label: "Back up every 6 hours", name: "Backup every 6 hours", action: "backup", every: 6, unit: "hours" },
  { label: "Stop in 5 minutes", name: "Stop in 5 minutes", action: "stop", every: 5, unit: "minutes", once: true, warn: true },
  { label: "Restart in 5 minutes", name: "Restart in 5 minutes", action: "restart", every: 5, unit: "minutes", once: true, warn: true },
  { label: "Stop in 1 hour", name: "Stop in 1 hour", action: "stop", every: 1, unit: "hours", once: true, warn: true },
  { label: "Start in 10 minutes", name: "Start in 10 minutes", action: "start", every: 10, unit: "minutes", once: true },
];

async function addPreset(s, p) {
  const { label, ...body } = p;
  return run(() => api("POST", `/servers/${s.id}/schedules`, { enabled: true, once: false, warn: false, command: "", ...body }), `${label}: set`);
}

/// The quick timer menu next to the power buttons.
function timerMenu(s, after) {
  const m = modal(`<h2>Timers for ${esc(s.name)}</h2>
    <p class="muted small">Repeating timers keep going until you turn them off in the Schedule tab. One-time timers run once. Restarts and stops warn players in chat 30 seconds before.</p>
    ${presetGrid()}
    <div class="modal-foot"><button data-close>Close</button><button class="btn-primary" id="custom-timer">${icon("plus")}Make your own</button></div>`);
  $$("[data-p]", m).forEach((b) => (b.onclick = async () => { if (await addPreset(s, PRESETS[Number(b.dataset.p)])) { closeModal(); after && after(); } }));
  $("#custom-timer", m).onclick = () => { closeModal(); scheduleModal(s, null, after || (() => {})); };
}

async function tabSchedule(s) {
  const { schedules } = await api("GET", `/servers/${s.id}/schedules`);
  $("#tab").innerHTML = `<section class="card flush"><div class="card-head"><div><h2>Schedules <span class="count">${schedules.length || ""}</span></h2><p class="muted small">Things that happen by themselves, again and again or once.</p></div><button class="btn-primary" id="j-new">${icon("plus")}Create schedule</button></div>
    ${schedules.length ? `<table><thead><tr><th>Name</th><th>Does</th><th>When</th><th>Next run</th><th>On</th><th></th></tr></thead><tbody>
    ${schedules.map((j) => `<tr><td class="c-name"><b>${esc(j.name)}</b></td><td>${esc(ACTIONS[j.action] || j.action)}${j.action === "command" ? `<div class="mono small muted cmd-lines">${esc(j.command)}</div>` : ""}</td>
      <td>${esc(fmtEvery(j))}${j.warn ? ` <span class="tag muted-tag" title="Warns players 30 seconds before">Warns players</span>` : ""}</td>
      <td class="muted">${j.enabled ? esc(fmtDate(j.next_run)) : j.once && j.last_run ? "Done " + esc(fmtDate(j.last_run)) : "Off"}</td>
      <td><label class="switch-row" title="${j.enabled ? "Turn off" : "Turn on"}"><input type="checkbox" data-en="${j.id}" aria-label="On" ${j.enabled ? "checked" : ""}><span class="switch"></span></label></td>
      <td class="actions"><button class="btn-sm" data-runj="${j.id}">${icon("play")}Run now</button> <button class="btn-icon" title="Edit" aria-label="Edit ${esc(j.name)}" data-edj="${j.id}">${icon("edit")}</button> <button class="btn-icon danger" title="Delete" aria-label="Delete ${esc(j.name)}" data-delj="${j.id}" data-name="${esc(j.name)}">${icon("trash")}</button></td></tr>`).join("")}
    </tbody></table>` : emptyBox("clock", "No schedules yet", "A schedule can restart the server every few hours, make backups or send commands. Start with a quick timer below.")}</section>
    <section class="card"><h2>Quick timers</h2><p class="muted small">One click sets it up. Restarts and stops warn players 30 seconds before.</p>${presetGrid()}</section>`;
  const reload = () => tabSchedule(s);
  $$("[data-p]").forEach((b) => (b.onclick = async () => { if (await addPreset(s, PRESETS[Number(b.dataset.p)])) reload(); }));
  $("#j-new").onclick = () => scheduleModal(s, null, reload);
  $$("[data-edj]").forEach((b) => (b.onclick = () => scheduleModal(s, schedules.find((j) => j.id === b.dataset.edj), reload)));
  $$("[data-en]").forEach((c) => (c.onchange = async () => {
    const j = schedules.find((x) => x.id === c.dataset.en);
    await run(() => api("PUT", `/servers/${s.id}/schedules/${j.id}`, { ...j, enabled: c.checked }), c.checked ? "Schedule on" : "Schedule off"); reload();
  }));
  $$("[data-runj]").forEach((b) => (b.onclick = async () => { await run(() => api("POST", `/servers/${s.id}/schedules/${b.dataset.runj}/run`), "Started. Watch the Terminal tab."); }));
  $$("[data-delj]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.name + "?", "The schedule stops and is removed.", "Delete"))) return;
    await run(() => api("DELETE", `/servers/${s.id}/schedules/${b.dataset.delj}`), "Deleted"); reload();
  }));
}

function scheduleModal(s, j, after) {
  const toLocal = (t) => { const d = new Date(t * 1000); d.setMinutes(d.getMinutes() - d.getTimezoneOffset()); return d.toISOString().slice(0, 16); };
  const m = modal(`<h2>${j ? "Edit schedule" : "New schedule"}</h2><form id="jf">
    <label><span>Name</span><input name="name" maxlength="60" required value="${esc(j ? j.name : "")}" placeholder="Nightly restart"></label>
    <div class="form-grid">
      <label><span>Action</span><select name="action">${Object.entries(ACTIONS).map(([k, v]) => `<option value="${k}">${v}</option>`).join("")}</select></label>
      <label><span>When</span><select name="once"><option value="0">Repeat every</option><option value="1">One time, in</option></select></label>
      <label><span id="every-label">Every</span><input name="every" type="number" min="1" max="10000" value="${j ? j.every : 8}" required></label>
      <label><span>Unit</span><select name="unit"><option value="minutes">Minutes</option><option value="hours">Hours</option><option value="days">Days</option></select></label>
    </div>
    <label id="cmd-wrap"><span>Command (one per line)</span><textarea name="command" rows="3" class="mono" placeholder="say Restart in 5 minutes">${esc(j ? j.command : "")}</textarea></label>
    <label><span>Or at this date and time (optional)</span><input name="first_run" type="datetime-local" value="${j && j.enabled ? toLocal(j.next_run) : ""}"></label>
    <label class="check" id="warn-wrap"><input type="checkbox" name="warn" ${j && j.warn ? "checked" : ""}> <span>Warn players in chat 30 seconds before</span></label>
    <label class="check"><input type="checkbox" name="enabled" ${!j || j.enabled ? "checked" : ""}> <span>On</span></label>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${j ? "Save" : "Create"}</button></div></form>`);
  const f = $("#jf", m);
  f.action.value = j ? j.action : "restart";
  f.unit.value = j ? j.unit : "hours";
  f.once.value = j && j.once ? "1" : "0";
  const showCmd = () => {
    $("#cmd-wrap", m).style.display = f.action.value === "command" ? "" : "none";
    $("#warn-wrap", m).style.display = ["restart", "stop"].includes(f.action.value) ? "" : "none";
    $("#every-label", m).textContent = f.once.value === "1" ? "In" : "Every";
  };
  f.action.onchange = showCmd; f.once.onchange = showCmd; showCmd();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { name: f.name.value, action: f.action.value, command: f.command.value, every: Number(f.every.value), unit: f.unit.value, enabled: f.enabled.checked, once: f.once.value === "1", warn: f.warn.checked };
    if (f.first_run.value) body.first_run = Math.floor(new Date(f.first_run.value).getTime() / 1000);
    const ok = j ? await run(() => api("PUT", `/servers/${s.id}/schedules/${j.id}`, body), "Saved") : await run(() => api("POST", `/servers/${s.id}/schedules`, body), "Schedule created");
    if (ok) { closeModal(); after(); }
  };
}

// ---------- metrics ----------
function lineChart(points, { unit = "", max = null, fmt = (v) => v.toFixed(0) } = {}) {
  const W = 460, H = 190, L = 62, B = 26;
  if (points.length < 2) return `<div class="empty small">Not enough data yet. Rusty Panel records every 30 seconds while the server runs.</div>`;
  const t0 = points[0][0], t1 = points[points.length - 1][0];
  const peak = Math.max(max ?? 0, ...points.map((p) => p[1])) || 1;
  // A round number at the top, so the lines across read easily.
  const step = 10 ** Math.floor(Math.log10(peak)), top = max && peak <= max ? max : (([1, 2, 3, 4, 5, 6, 8, 10].find((k) => k * step >= peak)) || 10) * step;
  const x = (t) => L + ((t - t0) / Math.max(1, t1 - t0)) * (W - L - 8);
  const y = (v) => H - B - (v / top) * (H - B - 12);
  const path = points.map((p, i) => `${i ? "L" : "M"}${x(p[0]).toFixed(1)},${y(p[1]).toFixed(1)}`).join(" ");
  const area = `${path} L${x(t1).toFixed(1)},${H - B} L${x(t0).toFixed(1)},${H - B} Z`;
  const time = (t) => new Date(t * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const data = esc(JSON.stringify(points.map((p) => [Math.round(x(p[0]) * 10) / 10, Math.round(y(p[1]) * 10) / 10, `${fmt(p[1])}${unit} at ${time(p[0])}`])));
  return `<div class="chart-box" data-points="${data}"><svg viewBox="0 0 ${W} ${H}" class="chart" role="img" aria-label="From ${time(t0)} to ${time(t1)}, highest ${esc(fmt(Math.max(...points.map((p) => p[1]))))}${unit}">
    ${[0, 0.5, 1].map((f) => `<line x1="${L}" x2="${W - 8}" y1="${y(top * f)}" y2="${y(top * f)}" class="grid-line"/><text x="${L - 8}" y="${y(top * f) + 4}" text-anchor="end" class="axis">${esc(fmt(top * f))}${unit}</text>`).join("")}
    <path d="${area}" class="chart-area"/><path d="${path}" class="chart-line"/><line class="chart-at" y1="12" y2="${H - B}"/><circle class="chart-dot" r="4"/>
    <text x="${L}" y="${H - 6}" class="axis">${time(t0)}</text><text x="${W - 8}" y="${H - 6}" text-anchor="end" class="axis">${time(t1)}</text></svg><div class="chart-tip"></div></div>`;
}

async function tabMetrics(s) {
  await drawMetrics(s, 1);
  every(30000, () => { if ($("#m-hours")) drawMetrics(s, Number($("#m-hours").value)).catch(() => {}); });
}

async function drawMetrics(s, hours) {
  const r = await api("GET", `/servers/${s.id}/metrics?hours=${hours}`);
  if (!$("#tab")) return;
  const pts = (k) => r.samples.map((x) => [x.t, x[k]]);
  const last = r.samples[r.samples.length - 1];
  const chart = (title, now, html) => `<section class="card"><div class="card-head"><h2>${title}</h2><b class="now">${now}</b></div>${html}</section>`;
  $("#tab").innerHTML = `<div class="sub-head"><p class="muted small">Recorded every 30 seconds while the server runs. History starts again when the panel restarts.</p>
      <select id="m-hours" aria-label="Time shown"><option value="1">Last hour</option><option value="6">Last 6 hours</option><option value="24">Last 24 hours</option></select></div>
      <div class="charts">
        ${chart("CPU", last ? last.cpu.toFixed(1) + "%" : "", lineChart(pts("cpu"), { unit: "%", max: 100 }))}
        ${chart("Memory", last ? fmtBytes(last.mem) : "", lineChart(r.samples.map((x) => [x.t, x.mem / 1048576]), { unit: " MB" }))}
        ${chart("Players", last ? last.players : "", lineChart(pts("players"), { max: 1, fmt: (v) => (Number.isInteger(v) ? String(v) : v.toFixed(1)) }))}
      </div>`;
  bindCharts($("#tab"));
  $("#m-hours").value = String(hours);
  $("#m-hours").onchange = (e) => run(() => drawMetrics(s, Number(e.target.value)));
}

// ---------- public status page ----------
async function pageStatus() {
  const r = await api("GET", "/status", undefined, { quiet401: true });
  const on = r.servers.filter((x) => x.status === "running").length;
  const html = `<div class="center-page status-page"><div class="status-wrap">
    <div class="brand">${brandHtml()}</div>
    <section class="card flush"><div class="card-head"><div><h1>Server status</h1>${r.servers.length ? `<p class="muted">${on === r.servers.length ? "Everything is online" : `${on} of ${r.servers.length} online`}</p>` : ""}</div></div>
    ${r.servers.length ? `<div class="p-list status-list">${r.servers.map((x) => `<div><span class="srv">${kindTile(x)}<span><b>${esc(x.name)}</b><small>${esc(EDITION_WORD[x.edition] || x.edition)}${x.version ? " &middot; " + esc(x.version) : ""}${x.port ? ` &middot; port ${x.port}` : ""}</small></span></span>
      <span class="row">${x.edition === "bot" ? "" : `<span class="muted small">${x.players}${x.max_players ? " / " + x.max_players : ""} players</span>`}${badge(x.status, statusWord(x))}</span></div>`).join("")}</div>`
      : emptyBox("server", "No servers are shown here yet", "An admin can turn this on in each server's Config.")}
    </section><p class="auth-foot"><a href="#/login">Sign in to manage them</a></p></div></div>`;
  if (!$(".status-page")) $("#app")._html = null;
  paint($("#app"), html);
  clearTimeout(state.statusTimer);
  state.statusTimer = setTimeout(() => { if (location.hash === "#/status") pageStatus().catch(() => {}); }, 15000);
}

const propRow = (k, v) => { const own = k === "server-port", off = own ? `disabled title="Set the port above, in Server settings"` : "";
  return `<tr><td><input class="k mono" aria-label="Setting" value="${esc(k)}" ${off}></td>
  <td>${["true", "false"].includes(v) ? `<select class="v mono" aria-label="${esc(k)}" ${off}><option ${v === "true" ? "selected" : ""}>true</option><option ${v === "false" ? "selected" : ""}>false</option></select>` : `<input class="v mono" aria-label="${esc(k || "Value")}" value="${esc(v)}" ${off}>`}</td><td class="actions"><button type="button" class="btn-icon danger" data-prm title="Remove from the list (the file keeps it)" aria-label="Remove from the list">${icon("x")}</button></td></tr>`; };

// ---------- users ----------
async function pageUsers() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  const users = await api("GET", "/users");
  await shell("users", `${pageHead("Users", "People who can sign in. A user only sees the servers you give them.", `<button class="btn-primary" id="u-new">${icon("plus")}Add user</button>`)}<section class="card flush">
    <table><thead><tr><th>Username</th><th>Role</th><th>Servers</th><th>Two-factor</th><th>Added</th><th></th></tr></thead><tbody>
    ${users.map((u) => `<tr><td class="c-name"><span class="who">${phIcon(u.username, "face round")}<span><b>${esc(u.username)}</b>${u.id === state.me.id ? ` <span class="muted small">(you)</span>` : ""}</span></span></td><td><span class="badge ${u.role === "admin" ? "accent" : ""}">${u.role === "admin" ? "Admin" : "User"}</span></td>
      <td class="muted">${u.role === "admin" ? "All servers" : u.servers.map((id) => `<span data-srv="${esc(id)}"></span>`).join(", ") || "None"}</td>
      <td>${u.two_factor ? `<span class="ok-text">${icon("check")}On</span>` : `<span class="muted">Off</span>`}</td>
      <td class="muted">${fmtDay(u.created)}</td>
      <td class="actions"><button class="btn-sm" data-edit="${u.id}">${icon("edit")}Edit</button>${u.id !== state.me.id ? ` <button class="btn-icon danger" title="Delete" aria-label="Delete ${esc(u.username)}" data-del="${u.id}" data-name="${esc(u.username)}">${icon("trash")}</button>` : ""}</td></tr>`).join("")}
    </tbody></table></section>`);
  // The server names are known once the menu has loaded them.
  $$("[data-srv]").forEach((e) => (e.textContent = (state.servers.find((s) => s.id === e.dataset.srv) || {}).name || "?"));
  $("#crumb").textContent = "Users";
  $("#u-new").onclick = () => run(() => userModal(null));
  $$("[data-edit]").forEach((b) => (b.onclick = () => run(() => userModal(users.find((u) => u.id === b.dataset.edit)))));
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.name + "?", "They won't be able to sign in any more.", "Delete"))) return;
    await run(() => api("DELETE", "/users/" + b.dataset.del), "User deleted"); pageUsers();
  }));
}

let PERMS = [];
async function userModal(u) {
  if (!PERMS.length) PERMS = (await api("GET", "/permissions")).permissions;
  const m = modal(`<h2>${u ? "Edit " + esc(u.username) : "Add a user"}</h2><form id="uf">
    ${u ? "" : `<label><span>Username</span><input name="username" autocomplete="off" autocapitalize="none" required></label>`}
    <label><span>${u ? "New password (leave empty to keep it)" : "Password"}</span><input name="password" type="password" autocomplete="new-password" ${u ? "" : "required"} minlength="8"></label>
    <label><span>Role</span><select name="role"><option value="user">User: only the servers picked below</option><option value="admin">Admin: everything</option></select></label>
    <div id="srv-pick"><h3>Servers this user can manage</h3>
      <div class="perm-grid">${state.servers.map((s) => yesNo(`name="srv" value="${s.id}"`, u && u.servers.includes(s.id), esc(s.name))).join("") || `<div class="muted small">No servers yet</div>`}</div>
      <h3>What they can do on those servers</h3>
      <div class="perm-grid">${PERMS.map((p) => yesNo(`name="perm" value="${p.id}"`, !u || (u.permissions || []).includes(p.id), esc(p.name))).join("")}</div></div>
    ${u && u.two_factor ? yesNo('name="reset2fa"', false, "Turn off their two-factor sign-in (if they lost their phone)") : ""}
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${u ? "Save" : "Add user"}</button></div></form>`);
  const f = $("#uf", m);
  passwordEye(f);
  f.role.value = u ? u.role : "user";
  const show = () => ($("#srv-pick", m).style.display = f.role.value === "admin" ? "none" : "");
  f.role.onchange = show; show();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const servers = $$("input[name=srv]:checked", f).map((c) => c.value);
    const body = { role: f.role.value, servers, permissions: $$("input[name=perm]:checked", f).map((c) => c.value) };
    if (f.reset2fa && f.reset2fa.checked) body.reset_2fa = true;
    if (f.password.value) body.password = f.password.value;
    const ok = u ? await run(() => api("PUT", "/users/" + u.id, body), "Saved")
      : await run(() => api("POST", "/users", { ...body, username: f.username.value, password: f.password.value }), "User added");
    if (ok) { closeModal(); pageUsers(); }
  };
}

// ---------- panel settings ----------
const ACCENTS = [["#e8743b", "Rust"], ["#5b8def", "Blue"], ["#4caf7a", "Green"], ["#9b6cf0", "Purple"], ["#e05561", "Red"], ["#e2b340", "Gold"], ["#2bb5b8", "Teal"], ["#e264a8", "Pink"]];

async function pageSettings() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  const [st, https] = await Promise.all([api("GET", "/settings"), api("GET", "/https").catch(() => ({ enabled: false }))]);
  const custom = !ACCENTS.some(([c]) => c === st.accent);
  const parts = [["s-look", "palette", "Look"], ["s-servers", "server", "Servers"], ["s-https", "lock", "HTTPS"], ["s-webhooks", "bell", "Webhooks"], ["s-curseforge", "store", "CurseForge"], ["s-catalog", "archive", "Bedrock catalog"], ["about", "info", "About and updates"]];
  await shell("settings", `${pageHead("Panel settings", "For the whole panel and everyone who uses it.")}
   <div class="with-index"><nav class="index" aria-label="Settings">${parts.map(([id, ic, n]) => `<a href="#/settings" data-to="${id}">${icon(ic)}${n}</a>`).join("")}</nav><div id="set-body">
    <section class="card" id="s-look"><h2>Look</h2><form id="look">
      <div class="form-grid">
        <label><span><b>Panel name</b></span><input name="panel_name" maxlength="40" value="${esc(st.panel_name)}" required></label>
        <label><span><b>Theme</b></span><select name="theme"><option value="dark">Dark</option><option value="light">Light</option></select></label>
      </div>
      <div class="lab">Accent colour</div>
      <div class="row swatches" id="swatches">
        ${ACCENTS.map(([c, n]) => `<button type="button" class="swatch ${c === st.accent ? "on" : ""}" data-c="${c}" title="${n}" aria-label="${n}" style="--c:${c}"></button>`).join("")}
        <label class="swatch-custom" title="Your own colour"><input type="color" id="acc-own" value="${custom ? esc(st.accent) : "#e8743b"}"> Your own</label>
      </div>
      <div class="row"><button class="btn-primary">Save look</button> <span class="muted small">Everyone who uses the panel sees this look.</span></div></form></section>
    <section class="card" id="s-servers"><h2>Servers</h2><form id="srv"><div class="form-grid">
      ${field("default_memory_mb", "Memory for new Java servers (MB)", "1024 MB is 1 GB", st.default_memory_mb, 'type="number" min="512" max="65536" step="256"')}
      ${field("max_backups", "Backups to keep per server", "0 keeps all. Over the limit, the oldest one is deleted.", st.max_backups, 'type="number" min="0" max="1000"')}
      </div><button class="btn-primary">Save</button></form></section>
    <section class="card" id="s-https"><h2>HTTPS</h2>${https.enabled
      ? `<div class="note">The panel uses HTTPS with ${https.kind === "self-signed" ? `a self-signed certificate made for ${esc((https.names || []).join(", "))}. Browsers show a warning for it the first time, like with Crafty: choose <b>Advanced</b>, then <b>Continue</b>.` : "your own certificate."}</div>
      ${https.from_env ? `<p class="muted small">The certificate comes from the RUSTY_TLS_CERT and RUSTY_TLS_KEY settings in Docker.</p>` : `<p class="muted">To use your own certificate (for example from Let's Encrypt), pick its PEM files. It's used straight away.</p>
      <form id="tls"><div class="form-grid"><label><span><b>Certificate</b> (fullchain.pem)</span><input type="file" name="cert" accept=".pem,.crt,.cer"></label>
        <label><span><b>Private key</b> (privkey.pem)</span><input type="file" name="key" accept=".pem,.key"></label></div>
        <div class="row"><button class="btn-primary">Use my certificate</button>${https.kind !== "self-signed" ? `<button type="button" id="tls-reset">Go back to self-signed</button>` : ""}</div></form>`}`
      : `<div class="note warn">HTTPS is off${https.wanted ? " because the certificate couldn't be loaded. The Docker logs say why." : " (RUSTY_HTTPS=off)."}</div>`}</section>
    <section class="card flush" id="s-webhooks"><div class="card-head"><div><h2>Webhooks</h2><p class="muted small">Get a message in Discord (or any app that takes webhooks) when a server starts, stops, crashes, makes a backup or a player joins.</p></div><button class="btn-sm" id="wh-new">${icon("plus")}Add webhook</button></div>
      <div id="wh-list">${loading}</div></section>
    <section class="card" id="s-curseforge"><h2>CurseForge</h2>
      <div class="note ${st.curseforge_key_set ? "" : "warn"}">${st.curseforge_key_set
        ? (st.curseforge_key_from_env ? "Using your key from the CURSEFORGE_API_KEY setting in Docker." : "Using your own key. It's never shown again here.")
        : st.curseforge_proxy
          ? `No key, so Rusty Panel uses the free public proxy at ${esc(st.curseforge_proxy)}. Someone else runs it: it's slow at busy times, it can stop working, and CurseForge may refuse downloads without a key. Searching still works.`
          : "No key and no proxy, so CurseForge is off in the store."}</div>
      <p class="muted">For full, reliable use, add your own free key: sign in at <a href="https://console.curseforge.com/" target="_blank" rel="noopener">console.curseforge.com</a>, open <b>API keys</b> and copy your key.</p>
      <form class="row in-line" id="cf"><input name="key" type="password" autocomplete="off" placeholder="Paste your CurseForge API key" aria-label="CurseForge API key" class="grow">
        <button class="btn-primary">Save key</button>${st.curseforge_key_set && !st.curseforge_key_from_env ? `<button type="button" class="btn-red" id="cf-rm">Remove key</button>` : ""}</form>
      <form id="cfp"><label class="no-gap"><span><b>Proxy used without a key</b> (empty turns it off)</span><span class="row in-line"><input name="proxy" class="grow" value="${esc(st.curseforge_proxy)}" placeholder="${esc(st.curseforge_proxy_default)}"><button>Save proxy</button></span></label></form></section>
    <section class="card flush" id="s-catalog"><div class="card-head"><div><h2>Bedrock add-on catalog</h2><p class="muted small">Each entry is a public GitHub repo. Installing it from the store downloads the .mcaddon or .mcpack from the repo's newest release.</p></div><div class="row"><button class="btn-sm" id="c-add">${icon("plus")}Add add-on</button><button class="btn-primary btn-sm" id="c-save">Save</button></div></div>
      <table class="props"><thead><tr><th>Name</th><th>Description</th><th>GitHub repo</th><th></th></tr></thead><tbody id="cat">${st.bedrock_catalog.map(catRow).join("")}</tbody></table></section></div></div>`);
  const drawAbout = (v) => { const old = $("#about"); const html = v ? aboutCard(v) : ""; if (old) old.outerHTML = html; else if ($("#set-body")) $("#set-body").insertAdjacentHTML("beforeend", html);
    if ($("#check-update")) $("#check-update").onclick = async () => { $("#check-update").disabled = true; drawAbout(await loadVersion(true)); if ($("#side-foot")) $("#side-foot").innerHTML = footHtml(); }; };
  loadVersion().then(drawAbout);
  $("#crumb").textContent = "Panel settings";
  // The list beside the settings: it goes to a part, and shows the one in view.
  const links = $$("[data-to]");
  links.forEach((a) => (a.onclick = (e) => { e.preventDefault(); $("#" + a.dataset.to)?.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth", block: "start" }); }));
  const inView = () => {
    if (!links[0].isConnected) return window.removeEventListener("scroll", inView);
    const atEnd = innerHeight + scrollY >= document.documentElement.scrollHeight - 4;
    const seen = links.filter((a) => { const s = $("#" + a.dataset.to); return s && s.getBoundingClientRect().top < 160; });
    const now = atEnd && scrollY > 0 ? links[links.length - 1] : seen[seen.length - 1] || links[0];
    links.forEach((a) => a.classList.toggle("active", a === now));
  };
  window.addEventListener("scroll", inView, { passive: true }); inView();
  drawWebhooks();
  $("#wh-new").onclick = () => webhookModal(null);
  if ($("#tls")) $("#tls").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (!f.cert.files[0] || !f.key.files[0]) return toast("Pick both the certificate and the key", true);
    const fd = new FormData(); fd.append("cert", f.cert.files[0]); fd.append("key", f.key.files[0]);
    if (await run(() => api("POST", "/https", fd), "Certificate saved. Reload the page to use it.")) pageSettings();
  };
  if ($("#tls-reset")) $("#tls-reset").onclick = async () => {
    if (!(await confirmBox("Go back to a self-signed certificate?", "Browsers will show a warning again the first time.", "Go back", false))) return;
    if (await run(() => api("POST", "/https/reset"), "Self-signed certificate made")) pageSettings();
  };
  const lf = $("#look");
  lf.theme.value = st.theme;
  let accent = st.accent;
  const preview = () => applyLook({ theme: lf.theme.value, accent });
  $$(".swatch").forEach((b) => (b.onclick = () => { accent = b.dataset.c; $$(".swatch").forEach((x) => x.classList.toggle("on", x === b)); preview(); }));
  $("#acc-own").oninput = (e) => { accent = e.target.value; $$(".swatch").forEach((x) => x.classList.remove("on")); preview(); };
  lf.theme.onchange = preview;
  lf.onsubmit = async (e) => {
    e.preventDefault();
    const r = await run(() => api("PUT", "/settings", { panel_name: lf.panel_name.value, theme: lf.theme.value, accent }), "Look saved");
    if (r) { applyLook(r); pageSettings(); }
  };
  $("#srv").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    await run(() => api("PUT", "/settings", { default_memory_mb: Number(f.default_memory_mb.value), max_backups: Number(f.max_backups.value) }), "Saved");
  };
  $("#cf").onsubmit = async (e) => {
    e.preventDefault();
    const key = e.target.key.value.trim();
    if (!key) return toast("Paste the key first", true);
    if (await run(() => api("PUT", "/settings", { curseforge_api_key: key }), "CurseForge key saved")) pageSettings();
  };
  $("#cfp").onsubmit = async (e) => {
    e.preventDefault();
    if (await run(() => api("PUT", "/settings", { curseforge_proxy: e.target.proxy.value }), "Proxy saved")) pageSettings();
  };
  if ($("#cf-rm")) $("#cf-rm").onclick = async () => {
    if (!(await confirmBox("Remove the CurseForge key?", "Without a key, CurseForge goes back to the public proxy.", "Remove"))) return;
    if (await run(() => api("PUT", "/settings", { curseforge_api_key: "" }), "Key removed")) pageSettings();
  };
  const bind = () => $$("[data-crm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
  bind();
  $("#c-add").onclick = () => { $("#cat").insertAdjacentHTML("beforeend", catRow({ name: "", description: "", repo: "" })); bind(); };
  $("#c-save").onclick = async () => {
    const bedrock_catalog = $$("#cat tr").map((tr) => ({ name: $(".n", tr).value.trim(), description: $(".d", tr).value.trim(), repo: $(".r", tr).value.trim() })).filter((c) => c.name || c.repo);
    await run(() => api("PUT", "/settings", { bedrock_catalog }), "Saved");
  };
}

// ---------- extensions ----------
const EXT_STATUS = { running: ["running", "Running"], starting: ["starting", "Starting"], restarting: ["starting", "Restarting"], off: ["stopped", "Off"] };
const extIcon = (x) => (x.icon ? `<img class="addon-icon" src="/api/extensions/${esc(x.id)}/icon" alt="">` : phIcon(x.name, "addon-icon ph"));
const tick = (attrs, on, text) => yesNo(attrs, on, esc(text));

async function pageExtensions() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  clearPage();
  await shell("extensions", `${pageHead("Extensions", "They add things to Rusty Panel itself. Other people make them, and each one can only do what you allow. Minecraft plugins and add-ons go in a server's Add-on store tab.", pickFile("Add extension", `id="x-up" accept=".zip"`))}
    <section class="card flush"><div id="x-list">${loading}</div></section>
    <section class="card"><div class="card-head"><h2>Make your own</h2><a class="btn btn-sm" href="/api/extensions/example" download>${icon("import")}Download the example</a></div>
      <p class="muted">An extension is a .zip with some JavaScript in it. The example says hello to players and counts their visits. It works as it is, and GUIDE.md inside explains everything an extension can use.</p></section>`);
  $("#crumb").textContent = "Extensions";
  $("#x-up").onchange = async (e) => {
    const file = e.target.files[0]; if (!file) return;
    const fd = new FormData(); fd.append("file", file, file.name);
    e.target.value = "";
    const r = await run(() => api("POST", "/extensions/review", fd));
    if (r) extReview(r);
  };
  await drawExtensions();
  every(4000, () => { if (!$("#modal-root").innerHTML) drawExtensions().catch(() => {}); });
}

async function drawExtensions() {
  const r = await api("GET", "/extensions");
  const box = $("#x-list"); if (!box) return;
  const row = (x) => {
    const [cls, word] = EXT_STATUS[x.status] || EXT_STATUS.off;
    const can = x.permissions.filter((p) => x.granted.includes(p.id)).map((p) => esc(p.name.toLowerCase())).join(", ");
    return `<div class="addon-row x-row" data-id="${esc(x.id)}">${extIcon(x)}<div class="addon-main">
        <div class="addon-name">${esc(x.name)} <span class="muted small">${esc(x.version)}${x.author ? " by " + esc(x.author) : ""}</span> ${badge(cls, word)}</div>
        <div class="addon-desc">${esc(x.description)}</div>
        <div class="muted small">Allowed: ${can || "nothing"}${x.memory ? ` &middot; ${fmtBytes(x.memory)}` : ""}</div>
        ${x.error ? `<div class="note warn small x-error-note">${esc(x.error)}</div>` : ""}</div>
      <label class="switch-row" title="${x.enabled ? "Turn off" : "Turn on"}"><input type="checkbox" data-xon aria-label="On" ${x.enabled ? "checked" : ""}><span class="switch"></span></label>
      <div class="row">${x.page && x.enabled ? `<a class="btn btn-sm" href="#/extension/${esc(x.id)}">Open</a>` : ""}<button class="btn-sm" data-xset>Settings</button><button class="btn-sm" data-xlog>Log</button><button class="btn-icon danger" data-xrm title="Remove" aria-label="Remove ${esc(x.name)}">${icon("trash")}</button></div></div>`;
  };
  if (!paint(box, (r.off ? `<div class="note warn">Extensions are off for the whole panel (RUSTY_EXTENSIONS=off in Docker).</div>` : "")
    + (r.extensions.length ? `<div class="addon-list">${r.extensions.map(row).join("")}</div>` : emptyBox("puzzle", "No extensions yet", "Press Add extension and pick a .zip, or start from the example below.")))) return;
  $$("[data-id]", box).forEach((el) => {
    // The newest answer, since the row stays while nothing in it changes.
    const now = async () => (await api("GET", "/extensions")).extensions.find((e) => e.id === el.dataset.id);
    const x = r.extensions.find((e) => e.id === el.dataset.id);
    $("[data-xon]", el).onchange = async (e) => {
      const on = e.target.checked;
      await run(() => api("PUT", "/extensions/" + x.id, { enabled: on }), `${x.name} is ${on ? "on" : "off"}`);
      pageExtensions();
    };
    $("[data-xset]", el).onclick = () => run(async () => extSettings(await now()));
    $("[data-xlog]", el).onclick = () => extLog(x);
    $("[data-xrm]", el).onclick = async () => {
      if (!(await confirmBox("Remove " + x.name + "?", "Its settings and everything it saved are deleted too. To only stop it, turn it off instead.", "Remove"))) return;
      await run(() => api("DELETE", "/extensions/" + x.id), "Removed"); pageExtensions();
    };
  });
}

// The permissions as tick boxes, and the servers the extension gets.
function extRights(permissions, granted, all, servers, fresh = []) {
  const perm = (p) => `<label class="x-perm"><input type="checkbox" name="perm" value="${esc(p.id)}" ${granted.includes(p.id) ? "checked" : ""}>
    <div><b>${esc(p.name)}</b>${p.risky ? ` <span class="tag x-risky">Only if you trust it</span>` : ""}${fresh.includes(p.id) ? ` <span class="tag">New</span>` : ""}
      <div class="muted small">${esc(p.note)}</div>${p.hosts.length ? `<div class="mono small">${p.hosts.map(esc).join(", ")}</div>` : ""}</div></label>`;
  return (permissions.length ? `<div class="x-perms">${permissions.map(perm).join("")}</div>` : `<div class="note small">It asks for nothing: it can't see your servers or use the internet.</div>`)
    + (permissions.some((p) => p.id !== "network") ? `<p style="margin:14px 0 6px"><b>On which servers?</b></p>${tick(`name="all"`, all, "All servers, also new ones")}
      <div class="x-servers">${state.servers.map((s) => tick(`name="srv" value="${esc(s.id)}"`, servers.includes(s.id), s.name)).join("")}</div>` : "")
    + `<div class="note warn small x-warn" style="display:none;margin:12px 0 0">It can read your console or files and also use the internet, so it could send what it reads to the websites above.</div>`;
}
function bindRights(m) {
  const all = $("[name=all]", m), warn = $(".x-warn", m);
  const ticked = (name) => $$(`[name=${name}]:checked`, m).map((c) => c.value);
  const show = () => {
    if (all) $(".x-servers", m).style.display = all.checked ? "none" : "";
    const on = ticked("perm");
    warn.style.display = on.includes("network") && (on.includes("files.read") || on.includes("console.read")) ? "" : "none";
  };
  $$("[name=perm],[name=all]", m).forEach((c) => c.addEventListener("change", show)); show();
  return () => ({ granted: ticked("perm"), all_servers: !!(all && all.checked), servers: ticked("srv") });
}

// What an uploaded extension is and wants, before anything of it runs.
function extReview(r) {
  const u = r.update, noName = "someone who gave no name";
  const m = modal(`<h2>${u ? "Update" : "Add"} ${esc(r.name)}?</h2>
    <p class="muted small" style="margin-top:-6px">${esc(r.id)} &middot; ${u && u.version ? esc(u.version) + " to " : ""}${esc(r.version)} &middot; ${r.author ? "by " + esc(r.author) : "no author given"}${r.website ? ` &middot; <a href="${esc(r.website)}" target="_blank" rel="noopener noreferrer">${esc(r.website)}</a>` : ""}</p>
    ${r.description ? `<p>${esc(r.description)}</p>` : ""}
    ${u && u.author !== null && u.author !== r.author ? `<div class="note warn small">The version you have is by ${esc(u.author || noName)}, and this one is by ${esc(r.author || noName)}. If you go on, it takes over the old one's settings, secrets and storage.</div>` : ""}
    <p style="margin:14px 0 6px"><b>It wants to:</b></p>
    ${extRights(r.permissions, u ? [...u.granted, ...u.new] : r.permissions.map((p) => p.id), u ? u.all_servers : true, u ? u.servers : [], u ? [...u.new, ...(u.new_hosts.length ? ["network"] : [])] : [])}
    <p class="muted small" style="margin-top:14px">Untick what you don't want to allow. Someone else wrote this and Rusty Panel hasn't checked it, so only add extensions from people you trust. It never gets your users, passwords, API keys or tokens, and it can't change files.</p>
    <div class="modal-foot"><button data-close>Cancel</button><button class="btn-primary" id="x-ok">${u ? "Update" : "Add and turn on"}</button></div>`);
  const rights = bindRights(m);
  $("#x-ok", m).onclick = async () => {
    const x = await run(() => api("POST", "/extensions/install", { token: r.token, ...rights() }), `${r.name} ${u ? "updated" : "added"}`);
    if (!x) return;
    await pageExtensions();
    if (!u && x.fields.length) extSettings(x);
  };
}

function extSettings(x) {
  const field = (f) => {
    const v = x.settings[f.key], n = `name="s:${esc(f.key)}"`;
    const label = `<b>${esc(f.label)}</b>${f.help ? ` &nbsp;${esc(f.help)}` : ""}`;
    if (f.type === "switch") return `<label class="switch-row"><input type="checkbox" ${n} ${v ? "checked" : ""}><span class="switch"></span><span>${label}</span></label>`;
    const input = f.type === "long" ? `<textarea ${n} rows="4">\n${esc(v)}</textarea>`
      : f.type === "choice" ? `<select ${n}>${f.options.map((o) => `<option ${o === v ? "selected" : ""} value="${esc(o)}">${esc(o)}</option>`).join("")}</select>`
      : f.type === "secret" ? `<input type="password" autocomplete="new-password" ${n} placeholder="${v.set ? "Saved. Type here to change it." : "Not set"}">`
      : `<input ${f.type === "number" ? `type="number" step="any"` : ""} ${n} value="${esc(v)}">`;
    return `<label><span>${label}</span>${input}</label>`;
  };
  const m = modal(`<h2>${esc(x.name)}</h2><form id="xf">
    ${x.fields.length ? x.fields.map(field).join("") : `<p class="muted small">This extension has no settings of its own.</p>`}
    <h3 style="margin-top:20px">What it may do</h3>${extRights(x.permissions, x.granted, x.all_servers, x.servers)}
    ${x.page ? `<h3 style="margin-top:20px">Its page</h3>${tick(`name="open"`, x.open_to_users, "Every user can open its page, not only admins")}` : ""}
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">Save</button></div></form>`);
  const rights = bindRights(m);
  $("#xf", m).onsubmit = async (e) => {
    e.preventDefault();
    const els = e.target.elements, settings = {};
    for (const f of x.fields) {
      const el = els["s:" + f.key];
      if (f.type === "secret" && !el.value) continue;
      settings[f.key] = f.type === "switch" ? el.checked : f.type === "number" ? Number(el.value) || 0 : el.value;
    }
    const body = { settings, ...rights() };
    if (x.page) body.open_to_users = els.open.checked;
    if (await run(() => api("PUT", "/extensions/" + x.id, body), "Saved")) pageExtensions();
  };
}

async function extLog(x) {
  const m = modal(`<h2>${esc(x.name)}: log</h2><div class="console x-log" id="x-log"></div>
    <div class="modal-foot" style="margin-top:14px">${x.enabled ? `<button id="x-re">Restart it</button>` : ""}<button class="btn-primary" data-close>Close</button></div>`, { wide: true });
  const box = $("#x-log", m);
  let last = null;
  const draw = async () => {
    const { lines } = await api("GET", `/extensions/${x.id}/log`);
    const text = JSON.stringify(lines);
    if (text === last || !box.isConnected) return;
    const atEnd = last === null || box.scrollTop + box.clientHeight >= box.scrollHeight - 30;
    last = text;
    box.innerHTML = lines.map((l) => `<div class="x-${esc(l.level)}"><span class="muted">${esc(new Date(l.time * 1000).toLocaleTimeString())}</span> ${esc(l.text)}</div>`).join("") || `<div class="muted">Nothing yet.</div>`;
    if (atEnd) box.scrollTop = box.scrollHeight;
  };
  await run(draw);
  const timer = setInterval(() => (box.isConnected ? draw().catch(() => {}) : clearInterval(timer)), 2000);
  if ($("#x-re", m)) $("#x-re", m).onclick = () => run(() => api("POST", `/extensions/${x.id}/restart`), "Restarted");
}

// An extension's own page. It runs in a locked frame and can only send messages to this page,
// which passes them on to that one extension.
async function pageExtension(id) {
  await shell("ext:" + id, `<div class="x-from muted small" id="x-from"></div><iframe id="x-frame" class="x-frame" sandbox="allow-scripts allow-forms" referrerpolicy="no-referrer"></iframe>`);
  const x = state.extPages.find((p) => p.id === id);
  $("#crumb").textContent = x ? x.name : "Extension";
  const frame = $("#x-frame");
  if (!x) { $("#x-from").remove(); frame.outerHTML = `<div class="card">${emptyBox("puzzle", "This page isn't there", "The extension may be off or removed.")}</div>`; return; }
  $("#x-from").textContent = `This page is from the extension ${x.name}${x.author ? " by " + x.author : ""}, not from Rusty Panel. Don't type your panel password here.`;
  frame.title = x.name;
  const answer = (m) => frame.contentWindow && frame.contentWindow.postMessage({ rustyPanel: 1, ...m }, "*");
  let busy = 0;
  const listen = async (e) => {
    if (!frame.isConnected) return window.removeEventListener("message", listen);
    if (e.source !== frame.contentWindow || !e.data || e.data.rustyPanel !== 1) return;
    const m = e.data;
    if (m.t === "ready") answer({ t: "hello", user: { name: state.me.username, admin: isAdmin() } });
    else if (m.t === "size") frame.style.height = Math.min(20000, Math.max(200, Number(m.height) || 0)) + "px";
    else if (m.t === "toast") { if ($$("#toasts .toast").length < 4) toast(`${x.name}: ${String(m.text).slice(0, 200)}`, !!m.error); }
    else if (m.t === "call") {
      if (busy >= 20) return answer({ t: "answer", n: m.n, err: "Too many calls at once" });
      busy++;
      try { answer({ t: "answer", n: m.n, ok: (await api("POST", `/extensions/${id}/call`, { name: String(m.name), data: m.data ?? null })).ok }); }
      catch (err) { answer({ t: "answer", n: m.n, err: err.message }); }
      finally { busy--; }
    }
  };
  window.addEventListener("message", listen);
  frame.src = `/api/extensions/${id}/page`;
}

// ---------- account ----------
async function pageAccount() {
  const me = await api("GET", "/me");
  state.me = me;
  await shell("account", `${pageHead("My account", `Signed in as <b>${esc(me.username)}</b>`)}<div class="grid-2">
    <section class="card"><h2>Change your password</h2><form id="pw">
    <label><span>Current password</span><input name="current" type="password" autocomplete="current-password" required></label>
    <label><span>New password</span><input name="new" type="password" autocomplete="new-password" minlength="8" required></label>
    <label><span>New password again</span><input name="new2" type="password" autocomplete="new-password" minlength="8" required></label>
    <button type="submit" class="btn-primary">Change password</button></form></section>
    <section class="card"><div class="card-head"><h2>Two-factor sign-in</h2>${me.two_factor ? `<span class="ok-text">${icon("check")}On</span>` : `<span class="muted small">Off</span>`}</div>
      ${me.two_factor
        ? `<p class="muted">Signing in asks for a code from your authenticator app.</p>
           <form id="tf-off" class="row in-line"><input name="password" type="password" placeholder="Your password" aria-label="Your password" autocomplete="current-password" class="grow" required><button class="btn-red">Turn off</button></form>`
        : `<p class="muted">Ask for a code from an app like Google Authenticator, Microsoft Authenticator or 2FAS when you sign in, so a stolen password isn't enough.</p>
           <button class="btn-primary" id="tf-on">${icon("lock")}Turn on two-factor sign-in</button>`}</section></div>
    <section class="card flush"><div class="card-head"><div><h2>API keys</h2><p class="muted small">A key lets a script or bot use the panel's API as you, by sending <span class="mono">Authorization: Bearer &lt;key&gt;</span>. It can do what you can, except change passwords, two-factor sign-in or keys.</p></div><button class="btn-sm" id="k-new">${icon("plus")}New key</button></div>
      <div id="k-list">${loading}</div></section>`);
  $("#crumb").textContent = "My account";
  passwordEye($("#pw"));
  $("#pw").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (f.new.value !== f.new2.value) return toast("The new passwords don't match", true);
    if (await run(() => api("POST", "/me/password", { current: f.current.value, new: f.new.value }), "Password changed")) f.reset();
  };
  if ($("#tf-on")) $("#tf-on").onclick = twoFactorModal;
  if ($("#tf-off")) $("#tf-off").onsubmit = async (e) => {
    e.preventDefault();
    if (await run(() => api("POST", "/me/2fa/off", { password: e.target.password.value }), "Two-factor sign-in is off")) pageAccount();
  };
  const drawKeys = async () => {
    const { keys } = await api("GET", "/me/keys");
    if (!$("#k-list")) return;
    $("#k-list").innerHTML = keys.length ? `<table><thead><tr><th>Name</th><th>Starts with</th><th>Made</th><th>Last used</th><th></th></tr></thead><tbody>
      ${keys.map((k) => `<tr><td class="c-name"><b>${esc(k.name)}</b></td><td class="mono">${esc(k.prefix)}…</td><td class="muted">${fmtDate(k.created)}</td><td class="muted">${k.last_used ? fmtDate(k.last_used) : "Never"}</td>
      <td class="actions"><button class="btn-icon danger" title="Delete" aria-label="Delete ${esc(k.name)}" data-kdel="${k.id}">${icon("trash")}</button></td></tr>`).join("")}</tbody></table>` : emptyBox("key", "No API keys");
    $$("[data-kdel]").forEach((b) => (b.onclick = async () => {
      if (!(await confirmBox("Delete this key?", "Anything that uses it stops working.", "Delete"))) return;
      if (await run(() => api("DELETE", "/me/keys/" + b.dataset.kdel), "Key deleted")) drawKeys();
    }));
  };
  drawKeys().catch((e) => toast(e.message, true));
  $("#k-new").onclick = async () => {
    const name = await promptBox("New API key", "What is it for?", "My bot");
    if (name === null) return;
    const r = await run(() => api("POST", "/me/keys", { name }));
    if (!r) return;
    modal(`<h2>Your new API key</h2><p class="muted">Copy it now. It isn't shown again.</p>
      <div class="row in-line"><input class="mono grow" readonly aria-label="Your new API key" value="${esc(r.key)}" id="k-val"><button id="k-copy">${icon("copy")}Copy</button></div>
      <div class="modal-foot"><button class="btn-primary" data-close>Done</button></div>`);
    $("#k-copy").onclick = () => copyText(r.key);
    drawKeys();
  };
}

// ---------- two-factor setup ----------
async function twoFactorModal() {
  const r = await run(() => api("POST", "/me/2fa/start"));
  if (!r) return;
  const m = modal(`<h2>Turn on two-factor sign-in</h2>
    <p class="muted small">1. Scan this with your authenticator app, or type the key by hand.</p>
    <div class="qr">${r.qr}</div>
    <p class="mono small" style="word-break:break-all;text-align:center">${esc(r.secret)}</p>
    <p class="muted small">2. Type the 6-digit code the app shows.</p>
    <form id="tf"><input name="code" inputmode="numeric" autocomplete="one-time-code" placeholder="123456" required>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">Turn on</button></div></form>`);
  $("#tf", m).onsubmit = async (e) => {
    e.preventDefault();
    const ok = await run(() => api("POST", "/me/2fa/confirm", { code: e.target.code.value }));
    if (!ok) return;
    modal(`<h2>Two-factor sign-in is on</h2>
      <p class="muted small">Keep these recovery codes somewhere safe. Each one signs you in once if you lose your phone. They aren't shown again.</p>
      <pre class="mono recovery">${ok.recovery_codes.map(esc).join("\n")}</pre>
      <div class="modal-foot"><button class="btn-sm" id="rc-copy">Copy</button><button class="btn-primary" data-close>I saved them</button></div>`);
    $("#rc-copy").onclick = () => { copyText(ok.recovery_codes.join("\n")); };
    pageAccount();
  };
}

// ---------- webhooks ----------
let WH_EVENTS = [];
async function drawWebhooks() {
  const r = await api("GET", "/webhooks");
  WH_EVENTS = r.events;
  if (!$("#wh-list")) return;
  const name = (id) => (WH_EVENTS.find((e) => e.id === id) || {}).name || id;
  $("#wh-list").innerHTML = r.webhooks.length ? `<table><thead><tr><th>Name</th><th>Events</th><th>On</th><th></th></tr></thead><tbody>
    ${r.webhooks.map((h) => `<tr><td class="c-name"><b>${esc(h.name)}</b> <span class="muted small">${h.kind === "discord" ? "Discord" : "JSON"}</span><div class="mono small muted brk">${esc(h.url)}</div></td>
      <td class="small">${h.events.map((e) => esc(name(e))).join(", ")}<div class="muted">${h.servers.length ? `${h.servers.length} server${h.servers.length > 1 ? "s" : ""}` : "All servers"}</div></td>
      <td><label class="switch-row"><input type="checkbox" data-won="${h.id}" aria-label="On" ${h.enabled ? "checked" : ""}><span class="switch"></span></label></td>
      <td class="actions"><button class="btn-sm" data-wtest="${h.id}">Test</button><button class="btn-icon" title="Edit" aria-label="Edit ${esc(h.name)}" data-wedit="${h.id}">${icon("edit")}</button><button class="btn-icon danger" title="Delete" aria-label="Delete ${esc(h.name)}" data-wdel="${h.id}">${icon("trash")}</button></td></tr>`).join("")}</tbody></table>`
    : emptyBox("bell", "No webhooks yet");
  $$("[data-wtest]").forEach((b) => (b.onclick = () => run(() => api("POST", `/webhooks/${b.dataset.wtest}/test`), "Test message sent")));
  $$("[data-wedit]").forEach((b) => (b.onclick = () => webhookModal(r.webhooks.find((h) => h.id === b.dataset.wedit))));
  $$("[data-won]").forEach((c) => (c.onchange = () => run(() => api("PUT", "/webhooks/" + c.dataset.won, { enabled: c.checked }), c.checked ? "Webhook on" : "Webhook off")));
  $$("[data-wdel]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete this webhook?", "It stops getting messages.", "Delete"))) return;
    if (await run(() => api("DELETE", "/webhooks/" + b.dataset.wdel), "Webhook deleted")) drawWebhooks();
  }));
}
function webhookModal(h) {
  const m = modal(`<h2>${h ? "Edit webhook" : "Add a webhook"}</h2><form id="whf">
    <label><span>Name</span><input name="name" value="${esc(h ? h.name : "")}" placeholder="Discord #server-log"></label>
    <label><span>Webhook address${h ? " (leave empty to keep it)" : ""}</span><input name="url" placeholder="https://discord.com/api/webhooks/..." ${h ? "" : "required"} autocomplete="off"></label>
    <p class="muted small">In Discord: Server settings, Integrations, Webhooks, New webhook, Copy webhook URL.</p>
    <label><span>Format</span><select name="kind"><option value="">Pick by the address</option><option value="discord">Discord</option><option value="json">JSON (Slack, Mattermost, Home Assistant and others)</option></select></label>
    <span class="muted small">Send a message when</span>
    <div class="perm-grid">${WH_EVENTS.map((e) => `<label class="check"><input type="checkbox" name="ev" value="${e.id}" ${!h ? (["start", "stop", "crash"].includes(e.id) ? "checked" : "") : h.events.includes(e.id) ? "checked" : ""}> <span>${esc(e.name)}</span></label>`).join("")}</div>
    <span class="muted small">For these servers (none picked means all)</span>
    <div class="perm-grid">${state.servers.map((s) => `<label class="check"><input type="checkbox" name="sv" value="${s.id}" ${h && h.servers.includes(s.id) ? "checked" : ""}> <span>${esc(s.name)}</span></label>`).join("") || `<div class="muted small">No servers yet</div>`}</div>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${h ? "Save" : "Add webhook"}</button></div></form>`, { wide: true });
  const f = $("#whf", m);
  f.kind.value = h ? h.kind : "";
  f.onsubmit = async (e) => {
    e.preventDefault();
    const body = { name: f.name.value, kind: f.kind.value, events: $$("input[name=ev]:checked", f).map((c) => c.value), servers: $$("input[name=sv]:checked", f).map((c) => c.value) };
    if (f.url.value.trim()) body.url = f.url.value.trim();
    const ok = h ? await run(() => api("PUT", "/webhooks/" + h.id, body), "Saved") : await run(() => api("POST", "/webhooks", body), "Webhook added");
    if (ok) { closeModal(); drawWebhooks(); }
  };
}

// ---------- audit log ----------
async function pageAudit() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  const { entries } = await api("GET", "/audit");
  await shell("audit", `${pageHead("Audit log", "Who did what in the panel, newest first (the last 500 changes).", `<label class="search">${icon("search")}<input id="au-q" type="search" placeholder="Find a user, server or action" aria-label="Find in the log"></label>`)}<section class="card flush">
    <table><thead><tr><th>When</th><th>Who</th><th>What</th><th>Server</th><th>Details</th></tr></thead><tbody id="au-rows"></tbody></table><div id="au-none"></div></section>`);
  $("#crumb").textContent = "Audit log";
  const draw = () => {
    const q = $("#au-q").value.toLowerCase();
    const rows = entries.filter((e) => !q || [e.user, e.action, e.server, e.detail].join(" ").toLowerCase().includes(q));
    $("#au-rows").innerHTML = rows.map((e) => `<tr><td class="muted nowrap">${fmtDate(e.time)}</td><td><span class="who">${phIcon(e.user, "face round")}${esc(e.user)}</span></td><td class="${e.action.startsWith("Failed") ? "st-failed" : ""}"><b>${esc(e.action)}</b></td><td>${esc(e.server)}</td><td class="mono small">${esc(e.detail)}</td></tr>`).join("");
    $("#au-none").innerHTML = rows.length ? "" : emptyBox("log", q ? "Nothing matches that" : "Nothing yet");
  };
  $("#au-q").oninput = draw;
  draw();
}

// ---------- import and clone ----------
async function importModal() {
  const src = await api("GET", "/import").catch(() => ({ available: false, folders: [] }));
  const m = modal(`<h2>Import a server</h2>
    <p class="muted small">Bring in a server you already have, like one from Crafty, with its worlds, plugins and settings.</p>
    <form id="imf">
      <label><span>Name</span><input name="name" required maxlength="60" placeholder="My survival world"></label>
      <div class="form-grid">
        <label><span>Edition</span><select name="edition"><option value="">Find out from the files</option><option value="java">Java</option><option value="bedrock">Bedrock</option></select></label>
        <label><span>Port</span><input name="port" type="number" min="1024" max="65535" placeholder="Pick for me"></label>
      </div>
      <label><span>From</span><select name="from"><option value="zip">A zip of the server folder</option>${src.folders.length ? `<option value="folder">A folder next to docker-compose.yml</option>` : ""}</select></label>
      <div id="im-zip"><input type="file" name="file" accept=".zip"><p class="muted small">Zip the server's folder (the one with server.properties in it) and pick the zip.</p></div>
      <div id="im-folder" style="display:none"><select name="folder">${src.folders.map((f) => `<option value="${esc(f.path)}">${esc(f.path)} (${esc(f.edition)})</option>`).join("")}</select>
        <p class="muted small">These are server folders found in the <span class="mono">data</span> folder next to docker-compose.yml. The files are copied; the folder stays as it is.</p></div>
      ${src.folders.length ? "" : `<p class="muted small">You can also copy a server folder into the <span class="mono">data</span> folder next to docker-compose.yml and import it from there.</p>`}
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="im-go">Import</button></div></form>`);
  const f = $("#imf", m);
  f.from.onchange = () => { $("#im-zip", m).style.display = f.from.value === "zip" ? "" : "none"; $("#im-folder", m).style.display = f.from.value === "folder" ? "" : "none"; };
  f.onsubmit = async (e) => {
    e.preventDefault();
    const fd = new FormData();
    fd.append("name", f.name.value); fd.append("edition", f.edition.value);
    if (f.port.value) fd.append("port", f.port.value);
    if (f.from.value === "zip") { if (!f.file.files[0]) return toast("Pick the zip first", true); fd.append("file", f.file.files[0]); }
    else fd.append("folder", f.folder.value);
    $("#im-go", m).disabled = true; $("#im-go", m).textContent = "Importing...";
    const r = await run(() => api("POST", "/import", fd), "Server imported");
    if (r) { closeModal(); location.hash = `#/server/${r.id}/terminal`; } else { $("#im-go", m).disabled = false; $("#im-go", m).textContent = "Import"; }
  };
}
async function cloneModal(s) {
  const name = await promptBox("Clone " + s.name, "Name of the copy", s.name + " (copy)");
  if (name === null) return;
  const r = await run(() => api("POST", `/servers/${s.id}/clone`, { name }), "Server cloned");
  if (r) location.hash = `#/server/${r.id}/terminal`;
}
