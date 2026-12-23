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
  const root = document.documentElement;
  root.dataset.theme = state.look.theme === "light" ? "light" : "dark";
  if (/^#[0-9a-f]{6}$/i.test(state.look.accent)) {
    root.style.setProperty("--accent", state.look.accent);
    root.style.setProperty("--accent-2", lighten(state.look.accent));
  }
  document.title = state.look.panel_name;
}
function brandHtml() {
  const n = state.look.panel_name || "Rusty Panel";
  const parts = n.split(" ");
  const last = parts.length > 1 ? parts.pop() : "";
  return `<img src="/logo.svg" alt=""><span>${esc(parts.join(" "))}${last ? ` <b>${esc(last)}</b>` : ""}</span>`;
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
  t.textContent = msg;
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
const fmtDate = (s) => (s ? new Date(s * 1000).toLocaleString() : "");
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
const badge = (status) => `<span class="badge ${esc(status)}">${esc(status)}</span>`;

function every(ms, fn) { const id = setInterval(fn, ms); state.timers.push(id); }
function clearPage() {
  closeModal();
  state.timers.forEach(clearInterval); state.timers = [];
  if (state.ws) { state.ws.onclose = null; state.ws.close(); state.ws = null; }
}

function modal(html, { wide = false } = {}) {
  const root = $("#modal-root");
  root.innerHTML = `<div class="modal-back"><div class="modal ${wide ? "wide" : ""}">${html}</div></div>`;
  const back = $(".modal-back", root);
  back.addEventListener("mousedown", (e) => { if (e.target === back) closeModal(); });
  $$("[data-close]", root).forEach((b) => b.addEventListener("click", closeModal));
  return $(".modal", root);
}
function closeModal() { $("#modal-root").innerHTML = ""; }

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

// ---------- routing ----------
const routes = [
  [/^#\/login$/, pageLogin],
  [/^#\/setup$/, pageSetup],
  [/^#\/?$/, pageDashboard],
  [/^#\/dashboard$/, pageDashboard],
  [/^#\/server\/([^/]+)(?:\/(\w+))?$/, pageServer],
  [/^#\/users$/, pageUsers],
  [/^#\/settings$/, pageSettings],
  [/^#\/account$/, pageAccount],
];

async function router() {
  clearPage();
  const hash = location.hash || "#/";
  if (!["#/login", "#/setup"].includes(hash) && !state.me) {
    try {
      const s = await api("GET", "/setup", undefined, { quiet401: true });
      if (s.needs_setup) { location.hash = "#/setup"; return; }
      state.me = await api("GET", "/me", undefined, { quiet401: true });
    } catch { location.hash = "#/login"; return; }
  }
  for (const [re, fn] of routes) {
    const m = hash.match(re);
    if (m) { try { await fn(...m.slice(1)); } catch (e) { toast(e.message, true); } return; }
  }
  location.hash = "#/";
}
window.addEventListener("hashchange", router);
window.addEventListener("load", async () => { await loadLook(); router(); });

// ---------- shell ----------
async function shell(active, html) {
  try { state.servers = await api("GET", "/servers"); } catch { state.servers = []; }
  const serverLinks = state.servers.map((s) =>
    `<a href="#/server/${s.id}" class="${active === s.id ? "active" : ""}"><span class="dot ${s.status}"></span><span class="ellip">${esc(s.name)}</span></a>`).join("");
  $("#app").innerHTML = `
  <div class="layout">
    <aside class="sidebar">
      <div class="brand">${brandHtml()}</div>
      <nav class="nav">
        <div class="nav-title">Main</div>
        <a href="#/dashboard" class="${active === "dashboard" ? "active" : ""}">&#9638; Dashboard</a>
        ${isAdmin() ? `<a href="#/users" class="${active === "users" ? "active" : ""}">&#9786; Users</a>
        <a href="#/settings" class="${active === "settings" ? "active" : ""}">&#9881; Panel settings</a>` : ""}
        <a href="#/account" class="${active === "account" ? "active" : ""}">&#128273; My account</a>
        <div class="nav-servers"><div class="nav-title">Servers</div>${serverLinks || `<div class="muted small" style="padding:4px 22px">No servers yet</div>`}</div>
      </nav>
      <div class="sidebar-foot">Rusty Panel <span id="panel-version"></span></div>
    </aside>
    <div class="main">
      <header class="topbar">
        <div class="muted" id="crumb"></div>
        <div class="user"><span>${esc(state.me.username)}</span><span class="badge">${esc(state.me.role)}</span>
          <div class="avatar">${esc(state.me.username[0].toUpperCase())}</div>
          <button class="btn-sm" id="logout">Sign out</button></div>
      </header>
      <main class="content">${html}</main>
    </div>
  </div>`;
  $("#logout").onclick = async () => { await run(() => api("POST", "/logout")); state.me = null; location.hash = "#/login"; };
}

// ---------- login and setup ----------
function authPage(title, sub, button, submit) {
  $("#app").innerHTML = `<div class="center-page"><div class="card auth-card">
    <div class="brand">${brandHtml()}</div>
    <h2>${esc(title)}</h2><p class="muted">${esc(sub)}</p>
    <form id="f">
      <label><span>Username</span><input name="username" autocomplete="username" required></label>
      <label><span>Password</span><input name="password" type="password" autocomplete="${button === "Sign in" ? "current-password" : "new-password"}" required></label>
      ${button !== "Sign in" ? `<label><span>Password again</span><input name="password2" type="password" autocomplete="new-password" required></label>` : ""}
      <button class="btn-primary" style="width:100%;justify-content:center">${esc(button)}</button>
    </form></div></div>`;
  $("#f").onsubmit = async (e) => {
    e.preventDefault();
    const f = Object.fromEntries(new FormData(e.target));
    if (f.password2 !== undefined && f.password !== f.password2) return toast("The passwords don't match", true);
    const me = await run(() => submit(f));
    if (me) { state.me = me; location.hash = "#/dashboard"; }
  };
}
async function pageLogin() {
  try { const s = await api("GET", "/setup"); if (s.needs_setup) { location.hash = "#/setup"; return; } } catch {}
  authPage("Sign in", "Sign in to manage your Minecraft servers.", "Sign in", (f) => api("POST", "/login", { username: f.username, password: f.password }, { quiet401: true }));
}
async function pageSetup() {
  authPage("Welcome to " + state.look.panel_name, "Create the first admin account. You can add more users later.", "Create admin",
    (f) => api("POST", "/setup", { username: f.username, password: f.password }));
}

// ---------- dashboard ----------
async function pageDashboard() {
  await shell("dashboard", `
    <div class="stats" id="host-stats"></div>
    <div class="card">
      <div class="card-head"><h2>Servers</h2>${isAdmin() ? `<button class="btn-primary" id="new-server">+ Create server</button>` : ""}</div>
      <div class="table-wrap" id="server-table"></div>
    </div>`);
  $("#crumb").textContent = "Dashboard";
  if (isAdmin()) $("#new-server").onclick = createServerModal;
  const draw = async () => {
    const [sys, servers] = await Promise.all([api("GET", "/system"), api("GET", "/servers")]);
    state.servers = servers;
    servers.forEach(syncNavDot);
    $("#panel-version").textContent = "v" + sys.version;
    const memPct = sys.memory_total ? (sys.memory_used / sys.memory_total) * 100 : 0;
    $("#host-stats").innerHTML = `
      <div class="stat"><div class="label">Host CPU</div><div class="value">${sys.cpu.toFixed(0)}%</div><div class="bar"><div style="width:${Math.min(100, sys.cpu)}%"></div></div></div>
      <div class="stat"><div class="label">Host memory</div><div class="value">${fmtBytes(sys.memory_used)}</div><div class="muted small">of ${fmtBytes(sys.memory_total)}</div><div class="bar"><div style="width:${memPct}%"></div></div></div>
      <div class="stat"><div class="label">Servers</div><div class="value">${sys.servers}</div><div class="muted small">${sys.running} running</div></div>
      <div class="stat"><div class="label">Players online</div><div class="value">${servers.reduce((n, s) => n + s.players.length, 0)}</div></div>`;
    $("#server-table").innerHTML = servers.length ? `<table>
      <thead><tr><th>Name</th><th>Status</th><th>Type</th><th>Players</th><th>CPU</th><th>Memory</th><th>Port</th><th></th></tr></thead>
      <tbody>${servers.map((s) => `<tr>
        <td><a href="#/server/${s.id}"><b>${esc(s.name)}</b></a></td>
        <td>${badge(s.status)}</td>
        <td><span class="badge ${s.edition}">${esc(s.edition)}</span> <span class="muted">${esc(verLabel(s))}</span></td>
        <td>${s.players.length}${s.max_players ? " / " + s.max_players : ""}</td>
        <td>${s.status === "running" ? s.cpu.toFixed(0) + "%" : "-"}</td>
        <td>${s.memory_used ? fmtBytes(s.memory_used) : "-"}</td>
        <td class="mono">${s.port}${s.edition === "bedrock" ? "/udp" : ""}</td>
        <td class="actions">${powerButtons(s, true)}</td></tr>`).join("")}</tbody></table>`
      : `<div class="empty">No servers yet. ${isAdmin() ? "Press <b>Create server</b> to make your first one." : "Ask an admin to give you a server."}</div>`;
    bindPower($("#server-table"), draw);
  };
  await draw();
  every(4000, () => draw().catch(() => {}));
}

function powerButtons(s, small = false) {
  const c = small ? "btn-sm " : "";
  const busy = ["installing", "starting", "stopping"].includes(s.status);
  return `${s.status === "stopped" ? `<button class="${c}btn-green" data-power="start" data-id="${s.id}">&#9654; Start</button>` : ""}
    ${s.status === "running" || s.status === "starting" ? `<button class="${c}btn-yellow" data-power="restart" data-id="${s.id}">&#8635; Restart</button>
    <button class="${c}btn-red" data-power="stop" data-id="${s.id}">&#9632; Stop</button>` : ""}
    ${busy && s.status !== "installing" ? `<button class="${c}" data-power="kill" data-id="${s.id}" title="Force the process to end">Kill</button>` : ""}`;
}
function bindPower(root, after) {
  $$("[data-power]", root).forEach((b) => (b.onclick = async () => {
    const action = b.dataset.power;
    if (action === "kill" && !(await confirmBox("Kill the server?", "This ends the process at once without saving. Use Stop when you can.", "Kill"))) return;
    b.disabled = true;
    await run(() => api("POST", `/servers/${b.dataset.id}/power`, { action }));
    after && after();
  }));
}

async function createServerModal() {
  const m = modal(`<h2>Create a server</h2>
    <form id="cs">
      <label><span>Name</span><input name="name" required maxlength="60" placeholder="My survival world"></label>
      <div class="form-grid">
        <label><span>Edition</span><select name="edition"><option value="java">Java Edition</option><option value="bedrock">Bedrock Edition</option></select></label>
        <label id="flavor-wrap"><span>Server type</span><select name="flavor"><option value="paper">Paper (plugins)</option><option value="vanilla">Vanilla</option><option value="custom">Custom jar (upload later)</option></select></label>
        <label><span>Version</span><select name="version"><option value="latest">Latest</option></select></label>
        <label><span>Port</span><input name="port" type="number" min="1024" max="65535" placeholder="Pick for me"></label>
        <label id="mem-wrap"><span>Memory (MB)</span><input name="memory_mb" type="number" min="512" step="256" value="2048"></label>
      </div>
      <div class="note small" id="port-note"></div>
      <label class="check"><input type="checkbox" name="accept_eula" required> <span style="margin:0;color:var(--text)">I accept the <a href="https://aka.ms/MinecraftEULA" target="_blank" rel="noopener">Minecraft EULA</a></span></label>
      <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary" id="cs-go">Create</button></div>
    </form>`);
  const f = $("#cs", m);
  const loadVersions = async () => {
    const edition = f.edition.value;
    $("#flavor-wrap", m).style.display = edition === "java" ? "" : "none";
    $("#mem-wrap", m).style.display = edition === "java" ? "" : "none";
    $("#port-note", m).innerHTML = edition === "java"
      ? "Java servers use TCP ports. In Docker, ports 25565 to 25575 are opened for you."
      : "Bedrock servers use UDP ports (the port and the one after it). In Docker, ports 19132 to 19141 are opened for you.";
    const flavor = edition === "java" ? f.flavor.value : "bedrock";
    f.version.innerHTML = `<option value="latest">Latest</option>`;
    if (flavor === "custom" || flavor === "bedrock") return;
    try {
      const v = await api("GET", "/versions/" + flavor);
      f.version.innerHTML = `<option value="latest">Latest</option>` + v.versions.slice(0, 80).map((x) => `<option>${esc(x)}</option>`).join("");
    } catch (e) { toast(e.message, true); }
  };
  f.edition.onchange = loadVersions; f.flavor.onchange = loadVersions;
  loadVersions();
  api("GET", "/settings").then((st) => { f.memory_mb.value = st.default_memory_mb; }).catch(() => {});
  f.onsubmit = async (e) => {
    e.preventDefault();
    const edition = f.edition.value;
    const body = { name: f.name.value, edition, flavor: edition === "java" ? f.flavor.value : "bedrock", version: f.version.value,
      memory_mb: Number(f.memory_mb.value) || 2048, accept_eula: f.accept_eula.checked };
    if (f.port.value) body.port = Number(f.port.value);
    $("#cs-go", m).disabled = true;
    const s = await run(() => api("POST", "/servers", body));
    $("#cs-go", m).disabled = false;
    if (s) { closeModal(); location.hash = `#/server/${s.id}`; }
  };
}

// ---------- server page ----------
const TABS = [["terminal", "Terminal"], ["players", "Players"], ["files", "Files"], ["backups", "Backups"], ["addons", "Add-on store"], ["config", "Config"], ["update", "Update Center"]];

async function pageServer(id, tab = "terminal") {
  const s = await api("GET", "/servers/" + id);
  await shell(id, `
    <div class="server-head">
      <div><h1>${esc(s.name)} <span id="sv-status">${badge(s.status)}</span></h1>
        <div class="muted"><span class="badge ${s.edition}">${esc(s.edition)}</span> ${esc(verLabel(s))} &middot; port <span class="mono">${s.port}${s.edition === "bedrock" ? "/udp" : ""}</span></div></div>
      <div class="row" id="sv-power"></div>
    </div>
    <div class="stats" id="sv-stats"></div>
    <div class="tabs">${TABS.map(([k, label]) => `<a href="#/server/${id}/${k}" class="${tab === k ? "active" : ""}">${label}</a>`).join("")}</div>
    <div id="tab"></div>`);
  $("#crumb").textContent = "Servers / " + s.name;
  const refresh = async () => {
    const cur = await api("GET", "/servers/" + id);
    $("#sv-status").innerHTML = badge(cur.status);
    syncNavDot(cur);
    $("#sv-power").innerHTML = powerButtons(cur);
    bindPower($("#sv-power"), refresh);
    $("#sv-stats").innerHTML = `
      <div class="stat"><div class="label">CPU</div><div class="value">${cur.status === "running" ? cur.cpu.toFixed(0) + "%" : "-"}</div></div>
      <div class="stat"><div class="label">Memory</div><div class="value">${cur.memory_used ? fmtBytes(cur.memory_used) : "-"}</div>${cur.edition === "java" ? `<div class="muted small">limit ${cur.memory_mb} MB</div>` : ""}</div>
      <div class="stat"><div class="label">Players</div><div class="value">${cur.players.length}${cur.max_players ? " / " + cur.max_players : ""}</div></div>
      <div class="stat"><div class="label">Uptime</div><div class="value">${fmtUptime(cur.started_at)}</div></div>`;
    return cur;
  };
  await refresh();
  every(3000, () => refresh().catch(() => {}));
  const tabs = { terminal: tabTerminal, players: tabPlayers, files: tabFiles, backups: tabBackups, addons: tabAddons, config: tabConfig, update: tabUpdate };
  await (tabs[tab] || tabTerminal)(s);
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
  $("#tab").innerHTML = `<div class="console" id="console"></div>
    <form class="console-input" id="cmd-form"><input id="cmd" placeholder="Type a command, like say Hello or list" autocomplete="off"><button class="btn-primary">Send</button></form>`;
  const box = $("#console");
  const add = (line) => {
    const atBottom = box.scrollTop + box.clientHeight >= box.scrollHeight - 30;
    const div = document.createElement("div");
    const l = cleanLine(line); div.className = lineClass(l); div.textContent = l;
    box.appendChild(div);
    while (box.childElementCount > 1500) box.firstChild.remove();
    if (atBottom) box.scrollTop = box.scrollHeight;
  };
  const connect = () => {
    const ws = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/servers/${s.id}/console`);
    state.ws = ws;
    ws.onmessage = (ev) => {
      const m = JSON.parse(ev.data);
      if (m.t === "history") { box.innerHTML = ""; m.d.forEach(add); box.scrollTop = box.scrollHeight; }
      else if (m.t === "line") add(m.d);
      else if (m.t === "status") $("#sv-status").innerHTML = badge(m.d);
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
    hist.push(c); hi = hist.length; input.value = "";
  };
  input.onkeydown = (e) => {
    if (e.key === "ArrowUp" && hi > 0) { hi--; input.value = hist[hi]; e.preventDefault(); }
    if (e.key === "ArrowDown") { hi = Math.min(hist.length, hi + 1); input.value = hist[hi] || ""; e.preventDefault(); }
  };
  input.focus();
}

async function tabPlayers(s) {
  const java = s.edition === "java";
  const draw = async () => {
    const [cur, known] = await Promise.all([api("GET", "/servers/" + s.id), api("GET", `/servers/${s.id}/players`)]);
    const acts = (name) => `<button class="btn-sm" data-pa="kick" data-n="${esc(name)}">Kick</button>
      <button class="btn-sm" data-pa="op" data-n="${esc(name)}">Make op</button>
      ${java ? `<button class="btn-sm btn-red" data-pa="ban" data-n="${esc(name)}">Ban</button>` : ""}`;
    const list = (title, names, action, label) => `<div class="card"><h3>${title} <span class="muted">(${names.length})</span></h3>
      ${names.length ? `<table><tbody>${names.map((n) => `<tr><td>${esc(n)}</td><td class="actions">${action ? `<button class="btn-sm" data-pa="${action}" data-n="${esc(n)}">${label}</button>` : ""}</td></tr>`).join("")}</tbody></table>` : `<div class="muted">None</div>`}</div>`;
    $("#tab").innerHTML = `
      ${cur.status !== "running" ? `<div class="note warn">The server is ${esc(cur.status)}. Start it to see who's online and to use player actions.</div>` : ""}
      <div class="card"><div class="card-head"><h2>Online now (${cur.players.length})</h2>
        <form class="row" id="pa-form"><input name="name" placeholder="Player name" style="width:180px" required>
          <select name="action" style="width:auto"><option value="whitelist">${java ? "Add to whitelist" : "Add to allowlist"}</option><option value="op">Make op</option><option value="deop">Remove op</option><option value="kick">Kick</option>${java ? `<option value="ban">Ban</option><option value="pardon">Unban</option>` : ""}</select>
          <button class="btn-primary">Do it</button></form></div>
        ${cur.players.length ? `<table><tbody>${cur.players.map((n) => `<tr><td><b>${esc(n)}</b></td><td class="actions">${acts(n)}</td></tr>`).join("")}</tbody></table>` : `<div class="empty">Nobody is online.</div>`}
      </div>
      <div class="grid">
        ${java ? list("Operators", known.ops, "deop", "Remove op") : ""}
        ${list(java ? "Whitelist" : "Allowlist", known.whitelist, "unwhitelist", "Remove")}
        ${java ? list("Banned", known.banned, "pardon", "Unban") : ""}
        ${java ? list("Seen before", known.seen, "op", "Make op") : ""}
      </div>`;
    $$("[data-pa]").forEach((b) => (b.onclick = async () => {
      await run(() => api("POST", `/servers/${s.id}/players`, { action: b.dataset.pa, name: b.dataset.n }), "Done");
      setTimeout(draw, 800);
    }));
    $("#pa-form").onsubmit = async (e) => {
      e.preventDefault();
      const f = e.target;
      await run(() => api("POST", `/servers/${s.id}/players`, { action: f.action.value, name: f.name.value }), "Done");
      setTimeout(draw, 800);
    };
  };
  await draw();
  every(5000, () => { if (!document.activeElement || !document.activeElement.closest("#pa-form")) draw().catch(() => {}); });
}

async function tabFiles(s, path = "") {
  const parts = path.split("/").filter(Boolean);
  const entries = await api("GET", `/servers/${s.id}/files?path=${enc(path)}`);
  const join = (n) => (path ? path + "/" : "") + n;
  $("#tab").innerHTML = `<div class="card">
    <div class="card-head">
      <div class="crumbs"><a href="#" data-dir="">&#128193; root</a>${parts.map((p, i) => ` / <a href="#" data-dir="${esc(parts.slice(0, i + 1).join("/"))}">${esc(p)}</a>`).join("")}</div>
      <div class="row"><button class="btn-sm" id="f-newfile">New file</button><button class="btn-sm" id="f-newdir">New folder</button>
        <label class="btn btn-sm btn-primary" style="margin:0">Upload<input type="file" id="f-up" multiple hidden></label></div>
    </div>
    <div class="dropzone small" id="drop">Drop files here to upload them to this folder</div>
    <div class="table-wrap"><table><thead><tr><th>Name</th><th>Size</th><th>Changed</th><th></th></tr></thead><tbody>
      ${parts.length ? `<tr><td colspan="4"><a href="#" data-dir="${esc(parts.slice(0, -1).join("/"))}">&#8617; ..</a></td></tr>` : ""}
      ${entries.map((e) => `<tr>
        <td><span class="file-name" data-${e.is_dir ? "dir" : "file"}="${esc(join(e.name))}"><span class="file-icon">${e.is_dir ? "&#128193;" : "&#128196;"}</span>${esc(e.name)}</span></td>
        <td>${e.is_dir ? "" : fmtBytes(e.size)}</td><td class="muted">${fmtDate(e.modified)}</td>
        <td class="actions">${e.is_dir ? "" : `<a class="btn btn-sm" href="/api/servers/${s.id}/files/download?path=${enc(join(e.name))}">Download</a>`}
          <button class="btn-sm" data-rename="${esc(join(e.name))}">Rename</button>
          <button class="btn-sm btn-red" data-del="${esc(join(e.name))}">Delete</button></td></tr>`).join("")}
      ${entries.length ? "" : `<tr><td colspan="4" class="empty">This folder is empty</td></tr>`}
    </tbody></table></div></div>`;
  const reload = () => tabFiles(s, path);
  $$("[data-dir]").forEach((a) => (a.onclick = (e) => { e.preventDefault(); tabFiles(s, a.dataset.dir); }));
  $$("[data-file]").forEach((a) => (a.onclick = () => editFile(s, a.dataset.file, reload)));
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
    toast(`Uploading ${files.length} file(s)...`);
    await run(() => api("POST", `/servers/${s.id}/files/upload?path=${enc(path)}`, fd), "Uploaded"); reload();
  };
  $("#f-up").onchange = (e) => upload(e.target.files);
  const drop = $("#drop");
  drop.ondragover = (e) => { e.preventDefault(); drop.classList.add("over"); };
  drop.ondragleave = () => drop.classList.remove("over");
  drop.ondrop = (e) => { e.preventDefault(); drop.classList.remove("over"); upload(e.dataTransfer.files); };
}

async function editFile(s, path, after) {
  const r = await run(() => api("GET", `/servers/${s.id}/files/content?path=${enc(path)}`));
  if (!r) return;
  const m = modal(`<div class="card-head"><h2 class="mono">${esc(path)}</h2><span class="muted small">Ctrl+S saves</span></div>
    <textarea class="editor" id="ed" spellcheck="false"></textarea>
    <div class="modal-foot"><button data-close>Close</button><button class="btn-primary" id="save">Save</button></div>`, { wide: true });
  const ed = $("#ed", m); ed.value = r.content;
  const save = async () => { await run(() => api("PUT", `/servers/${s.id}/files/content`, { path, content: ed.value }), "Saved"); after && after(); };
  $("#save", m).onclick = save;
  ed.onkeydown = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "s") { e.preventDefault(); save(); }
    if (e.key === "Tab") { e.preventDefault(); const p = ed.selectionStart; ed.setRangeText("    ", p, ed.selectionEnd, "end"); }
  };
}

async function tabBackups(s) {
  const list = await api("GET", `/servers/${s.id}/backups`);
  $("#tab").innerHTML = `<div class="card">
    <div class="card-head"><h2>Backups</h2><button class="btn-primary" id="b-new">Back up now</button></div>
    <p class="muted small">A backup is a zip of the whole server folder. Restoring replaces the server folder with the backup, so stop the server first.</p>
    ${list.length ? `<table><thead><tr><th>Backup</th><th>Size</th><th>Made</th><th></th></tr></thead><tbody>
      ${list.map((b) => `<tr><td class="mono">${esc(b.name)}</td><td>${fmtBytes(b.size)}</td><td class="muted">${fmtDate(b.created)}</td>
        <td class="actions"><a class="btn btn-sm" href="/api/servers/${s.id}/backups/${enc(b.name)}">Download</a>
        <button class="btn-sm btn-yellow" data-restore="${esc(b.name)}">Restore</button>
        <button class="btn-sm btn-red" data-del="${esc(b.name)}">Delete</button></td></tr>`).join("")}
    </tbody></table>` : `<div class="empty">No backups yet.</div>`}</div>`;
  $("#b-new").onclick = async (e) => {
    e.target.disabled = true; e.target.textContent = "Backing up...";
    await run(() => api("POST", `/servers/${s.id}/backups`), "Backup made"); tabBackups(s);
  };
  $$("[data-restore]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Restore " + b.dataset.restore + "?", "Everything in the server folder is replaced by this backup. Changes since then are lost.", "Restore"))) return;
    await run(() => api("POST", `/servers/${s.id}/backups/${enc(b.dataset.restore)}/restore`), "Restored");
  }));
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.del + "?", "This backup will be gone for good.", "Delete"))) return;
    await run(() => api("DELETE", `/servers/${s.id}/backups/${enc(b.dataset.del)}`), "Deleted"); tabBackups(s);
  }));
}

async function tabAddons(s) {
  const java = s.edition === "java";
  const { sources } = await api("GET", `/servers/${s.id}/addons/sources`);
  $("#tab").innerHTML = `
    <div class="card"><div class="card-head"><h2>Installed</h2>
      <label class="btn btn-sm" style="margin:0">Upload ${java ? ".jar / .zip" : ".mcaddon / .mcpack / .mcworld"}<input type="file" id="a-up" multiple hidden accept="${java ? ".jar,.zip" : ".mcaddon,.mcpack,.mcworld,.zip"}"></label></div>
      <div id="installed"><div class="spinner"></div></div></div>
    <div class="card"><div class="card-head"><h2>Add-on store</h2>
      <form class="row" id="search" style="flex:1;max-width:720px">
        <select name="source" style="width:auto">${sources.map((x) => `<option value="${x.id}">${esc(x.label)}</option>`).join("")}</select>
        <select name="kind" style="width:auto"></select>
        <input name="q" placeholder="Search add-ons" class="grow" style="width:auto">
        <button class="btn-primary">Search</button></form></div>
      <div id="source-note"></div>
      <div class="grid" id="results"></div>
      <div class="row" style="justify-content:center;margin-top:14px" id="more"></div></div>`;
  const f = $("#search");
  const notes = {
    modrinth: s.flavor === "vanilla"
      ? `<div class="note">Vanilla servers can't run plugins. Data packs work, or switch to a Paper server for plugins.</div>`
      : `<div class="note small">From <a href="https://modrinth.com" target="_blank" rel="noopener">Modrinth</a>, matched to your server's version.</div>`,
    catalog: `<div class="note small">Add-ons from GitHub releases. Admins can add more in Panel settings. Add-ons that need experiments, like Beta APIs, only work in a world that had them turned on when it was made: make the world in Minecraft with them on and upload it in Files.</div>`,
    curseforge: `<div class="note small">From <a href="https://www.curseforge.com/minecraft${java ? "" : "-bedrock"}" target="_blank" rel="noopener">CurseForge</a>${java ? ", matched to your server's version" : ""}. Some authors only allow downloads on the CurseForge site; for those, download the file there and use Upload.</div>`,
  };
  const pickSource = () => {
    const src = sources.find((x) => x.id === f.source.value);
    f.kind.innerHTML = src.kinds.map((k) => `<option value="${k.id}">${esc(k.label)}</option>`).join("");
    f.kind.style.display = src.kinds.length > 1 ? "" : "none";
    f.q.placeholder = src.id === "modrinth" ? "Search plugins, like WorldEdit or EssentialsX" : src.id === "catalog" ? "Search the catalog" : "Search CurseForge";
    $("#source-note").innerHTML = src.ready ? notes[src.id] || ""
      : `<div class="note warn">CurseForge needs an API key. ${isAdmin() ? `Add it in <a href="#/settings">Panel settings</a>.` : "Ask an admin to add it in Panel settings."}</div>`;
    $("#results").innerHTML = ""; $("#more").innerHTML = "";
    if (src.ready) search();
  };
  const drawInstalled = async () => {
    const r = await api("GET", `/servers/${s.id}/addons/installed`);
    $("#installed").innerHTML = r.items.length ? `<table><tbody>${r.items.map((i) => `<tr><td><b>${esc(i.name)}</b></td><td class="muted">${esc(i.kind)}${i.version ? " " + esc(Array.isArray(i.version) ? i.version.join(".") : i.version) : ""}</td>
      <td class="actions"><button class="btn-sm btn-red" data-rm="${esc(i.id)}" data-name="${esc(i.name)}">Remove</button></td></tr>`).join("")}</tbody></table>`
      : `<div class="muted">Nothing installed yet.</div>`;
    $$("[data-rm]").forEach((b) => (b.onclick = async () => {
      if (!(await confirmBox("Remove " + b.dataset.name + "?", "It will be deleted from the server. Restart the server afterwards.", "Remove"))) return;
      await run(() => api("POST", `/servers/${s.id}/addons/remove`, { id: b.dataset.rm }), "Removed"); drawInstalled();
    }));
  };
  let offset = 0;
  const search = async (append = false) => {
    const source = f.source.value, kind = f.kind.value;
    if (!append) offset = 0;
    const res = await run(() => api("GET", `/servers/${s.id}/addons/search?source=${source}&q=${enc(f.q.value)}&kind=${kind}&offset=${offset}`));
    if (!res) return;
    const html = res.items.map((i) => `<div class="store-item">
        ${i.icon ? `<img src="${esc(i.icon)}" alt="" loading="lazy" referrerpolicy="no-referrer">` : `<div class="ph">${esc((i.title || "?")[0])}</div>`}
        <div class="body"><div class="title"><a href="${esc(i.url)}" target="_blank" rel="noopener">${esc(i.title)}</a></div>
          <div class="muted small">by ${esc(i.author)}${i.downloads ? " &middot; " + Number(i.downloads).toLocaleString() + " downloads" : ""}</div>
          <div class="desc">${esc(i.description)}</div>
          <div class="foot"><span class="badge">${esc(sources.find((x) => x.id === source).label)}</span><button class="btn-sm btn-primary" data-inst="${esc(i.id)}">Install</button></div></div></div>`).join("");
    if (append) $("#results").insertAdjacentHTML("beforeend", html); else $("#results").innerHTML = html || `<div class="empty">Nothing found.</div>`;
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
    if (r) toast("Installed " + r.installed.join(", ") + ". " + (r.hint || "Restart the server to load it."));
    e.target.value = ""; drawInstalled();
  };
  drawInstalled().catch((e) => toast(e.message, true));
  pickSource();
}

async function tabUpdate(s) {
  const java = s.edition === "java";
  const canDownload = s.flavor !== "custom";
  let versions = [];
  if (s.flavor === "vanilla" || s.flavor === "paper") { try { versions = (await api("GET", "/versions/" + s.flavor)).versions; } catch (e) { toast(e.message, true); } }
  $("#tab").innerHTML = `
    <div class="card"><h2>Installed</h2>
      <div class="kv"><div><span>Edition</span>${esc(s.edition)}</div><div><span>Type</span>${esc(s.flavor)}</div><div><span>Version</span>${esc(s.version)}</div></div></div>
    ${canDownload ? `<div class="card"><h2>${java ? "Change version" : "Get the newest Bedrock server"}</h2>
      <p class="muted small">Rusty Panel downloads the server for you. Worlds and settings stay. Stop the server and make a backup first.${java ? " Going back to an older version can break a world." : ""}</p>
      <div class="row">${versions.length ? `<select id="upd-v" style="width:auto"><option value="latest">Latest</option>${versions.slice(0, 120).map((v) => `<option ${v === s.version ? "selected" : ""}>${esc(v)}</option>`).join("")}</select>` : ""}
      <button class="btn-yellow" id="upd">${java ? "Install this version" : "Download and install latest"}</button></div></div>` : ""}
    <div class="card"><h2>Upload server files yourself</h2>
      <p class="muted small">${java
        ? "Upload a server .jar (for example Fabric, Forge, Purpur or any jar you trust). It's saved as server.jar."
        : `If the download doesn't work, get the <b>Ubuntu (Linux)</b> server zip from <a href="https://www.minecraft.net/en-us/download/server/bedrock" target="_blank" rel="noopener">minecraft.net</a> and upload it here. Your worlds, server.properties, allowlist and permissions are kept.`}</p>
      <label class="btn btn-primary" style="margin:0">Choose ${java ? ".jar" : ".zip"} file<input type="file" id="upd-file" hidden accept="${java ? ".jar" : ".zip"}"></label>
      <span class="muted small" id="upd-msg"></span></div>`;
  if ($("#upd")) $("#upd").onclick = async () => {
    const v = $("#upd-v") ? $("#upd-v").value : "latest";
    if (!(await confirmBox("Install " + (v === "latest" ? "the latest version" : v) + "?", "The server software is replaced. Worlds and settings stay.", "Install", false))) return;
    if (await run(() => api("POST", `/servers/${s.id}/reinstall`, { version: v }), "Installing. Watch the Terminal tab.")) location.hash = `#/server/${s.id}/terminal`;
  };
  $("#upd-file").onchange = async (e) => {
    const file = e.target.files[0]; if (!file) return;
    const fd = new FormData(); fd.append("file", file, file.name);
    $("#upd-msg").textContent = "Uploading " + file.name + "...";
    const r = await run(() => api("POST", `/servers/${s.id}/install-upload`, fd), "Server files installed");
    $("#upd-msg").textContent = "";
    if (r) pageServer(s.id, "update");
  };
}

async function tabConfig(s) {
  const java = s.edition === "java";
  const props = (await api("GET", `/servers/${s.id}/properties`)).properties;
  $("#tab").innerHTML = `
    <div class="card"><h2>Panel settings</h2>
      <form id="cfg"><div class="form-grid">
        <label><span>Name</span><input name="name" value="${esc(s.name)}" maxlength="60"></label>
        <label><span>Port${java ? "" : " (UDP; the next port is used for IPv6)"}</span><input name="port" type="number" min="1024" max="65535" value="${s.port}"></label>
        ${java ? `<label><span>Memory (MB)</span><input name="memory_mb" type="number" min="512" step="256" value="${s.memory_mb}"></label>
        <label><span>Extra Java arguments</span><input name="java_args" value="${esc(s.java_args)}" placeholder="-XX:+UseG1GC"></label>` : ""}
      </div>
      <label class="check"><input type="checkbox" name="auto_start" ${s.auto_start ? "checked" : ""}> <span style="margin:0;color:var(--text)">Start this server when the panel starts</span></label>
      <button class="btn-primary">Save</button> <span class="muted small">Port and memory changes apply at the next start.</span></form></div>
    <div class="card"><div class="card-head"><h2>server.properties</h2><div class="row"><button class="btn-sm" id="p-add">Add setting</button><button class="btn-primary btn-sm" id="p-save">Save</button></div></div>
      ${props.length ? "" : `<div class="muted small">The server writes this file the first time it starts.</div>`}
      <div class="table-wrap"><table><tbody id="props">${props.map(([k, v]) => propRow(k, v)).join("")}</tbody></table></div></div>
    ${isAdmin() ? `<div class="card" style="border-color:rgba(224,85,97,.4)"><h2>Delete server</h2>
      <p class="muted small">Deletes the server and its files. Backups are kept unless you tick the box.</p>
      <label class="check"><input type="checkbox" id="del-b"> <span style="margin:0;color:var(--text)">Also delete its backups</span></label>
      <button class="btn-red" id="del">Delete this server</button></div>` : ""}`;
  $("#cfg").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    const body = { name: f.name.value, port: Number(f.port.value), auto_start: f.auto_start.checked };
    if (java) { body.memory_mb = Number(f.memory_mb.value); body.java_args = f.java_args.value; }
    if (await run(() => api("PUT", "/servers/" + s.id, body), "Saved")) pageServer(s.id, "config");
  };
  const bindRows = () => $$("[data-prm]").forEach((b) => (b.onclick = () => b.closest("tr").remove()));
  bindRows();
  $("#p-add").onclick = () => { $("#props").insertAdjacentHTML("beforeend", propRow("", "")); bindRows(); };
  $("#p-save").onclick = async () => {
    const pairs = $$("#props tr").map((tr) => [$("input.k", tr).value.trim(), $("input.v", tr).value]).filter(([k]) => k);
    await run(() => api("PUT", `/servers/${s.id}/properties`, { properties: pairs }), "Saved. Restart the server to use the new settings.");
  };
  if ($("#del")) $("#del").onclick = async () => {
    if (!(await confirmBox("Delete " + s.name + "?", "The server and all its files will be deleted. This can't be undone.", "Delete"))) return;
    if (await run(() => api("DELETE", `/servers/${s.id}?delete_backups=${$("#del-b").checked}`), "Server deleted")) location.hash = "#/dashboard";
  };
}
const propRow = (k, v) => `<tr><td style="width:40%"><input class="k mono" value="${esc(k)}" ${k === "server-port" ? "disabled title='Set the port in Panel settings'" : ""}></td>
  <td><input class="v mono" value="${esc(v)}" ${k === "server-port" ? "disabled" : ""}></td><td class="actions"><button class="btn-sm" data-prm title="Remove from the list (the file keeps it)">&times;</button></td></tr>`;

// ---------- users ----------
async function pageUsers() {
  if (!isAdmin()) { location.hash = "#/"; return; }
  const users = await api("GET", "/users");
  await shell("users", `<div class="card"><div class="card-head"><h2>Users</h2><button class="btn-primary" id="u-new">+ Add user</button></div>
    <table><thead><tr><th>Username</th><th>Role</th><th>Servers</th><th>Added</th><th></th></tr></thead><tbody>
    ${users.map((u) => `<tr><td><b>${esc(u.username)}</b>${u.id === state.me.id ? ` <span class="muted small">(you)</span>` : ""}</td><td><span class="badge">${esc(u.role)}</span></td>
      <td class="muted">${u.role === "admin" ? "All servers" : u.servers.map((id) => esc((state.servers.find((s) => s.id === id) || {}).name || "?")).join(", ") || "None"}</td>
      <td class="muted">${fmtDate(u.created)}</td>
      <td class="actions"><button class="btn-sm" data-edit="${u.id}">Edit</button>${u.id !== state.me.id ? ` <button class="btn-sm btn-red" data-del="${u.id}" data-name="${esc(u.username)}">Delete</button>` : ""}</td></tr>`).join("")}
    </tbody></table></div>`);
  $("#crumb").textContent = "Users";
  $("#u-new").onclick = () => userModal(null);
  $$("[data-edit]").forEach((b) => (b.onclick = () => userModal(users.find((u) => u.id === b.dataset.edit))));
  $$("[data-del]").forEach((b) => (b.onclick = async () => {
    if (!(await confirmBox("Delete " + b.dataset.name + "?", "They won't be able to sign in any more.", "Delete"))) return;
    await run(() => api("DELETE", "/users/" + b.dataset.del), "User deleted"); pageUsers();
  }));
}

function userModal(u) {
  const m = modal(`<h2>${u ? "Edit " + esc(u.username) : "Add a user"}</h2><form id="uf">
    ${u ? "" : `<label><span>Username</span><input name="username" required></label>`}
    <label><span>${u ? "New password (leave empty to keep it)" : "Password"}</span><input name="password" type="password" autocomplete="new-password" ${u ? "" : "required"} minlength="8"></label>
    <label><span>Role</span><select name="role"><option value="user">User: only the servers picked below</option><option value="admin">Admin: everything</option></select></label>
    <div id="srv-pick"><span class="muted small">Servers this user can manage</span>
      ${state.servers.map((s) => `<label class="check"><input type="checkbox" name="srv" value="${s.id}" ${u && u.servers.includes(s.id) ? "checked" : ""}> <span style="margin:0;color:var(--text)">${esc(s.name)}</span></label>`).join("") || `<div class="muted small">No servers yet</div>`}</div>
    <div class="modal-foot"><button type="button" data-close>Cancel</button><button class="btn-primary">${u ? "Save" : "Add user"}</button></div></form>`);
  const f = $("#uf", m);
  f.role.value = u ? u.role : "user";
  const toggle = () => ($("#srv-pick", m).style.display = f.role.value === "admin" ? "none" : "");
  f.role.onchange = toggle; toggle();
  f.onsubmit = async (e) => {
    e.preventDefault();
    const servers = $$("input[name=srv]:checked", f).map((c) => c.value);
    const body = { role: f.role.value, servers };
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
  const st = await api("GET", "/settings");
  const custom = !ACCENTS.some(([c]) => c === st.accent);
  await shell("settings", `
    <div class="card"><h2>Look</h2><form id="look">
      <div class="form-grid">
        <label><span>Panel name</span><input name="panel_name" maxlength="40" value="${esc(st.panel_name)}" required></label>
        <label><span>Theme</span><select name="theme"><option value="dark">Dark</option><option value="light">Light</option></select></label>
      </div>
      <span class="muted small">Accent colour</span>
      <div class="row" id="swatches" style="margin:6px 0 16px">
        ${ACCENTS.map(([c, n]) => `<button type="button" class="swatch ${c === st.accent ? "on" : ""}" data-c="${c}" title="${n}" style="background:${c}"></button>`).join("")}
        <label class="swatch-custom" title="Your own colour"><input type="color" id="acc-own" value="${custom ? esc(st.accent) : "#e8743b"}"> Own</label>
      </div>
      <button class="btn-primary">Save look</button> <span class="muted small">Everyone who uses the panel sees this look.</span></form></div>
    <div class="card"><h2>Servers</h2><form id="srv"><div class="form-grid">
      <label><span>Memory for new Java servers (MB)</span><input name="default_memory_mb" type="number" min="512" max="65536" step="256" value="${st.default_memory_mb}"></label>
      <label><span>Backups to keep per server (0 keeps all)</span><input name="max_backups" type="number" min="0" max="1000" value="${st.max_backups}"></label>
      </div><button class="btn-primary">Save</button> <span class="muted small">When a new backup goes over the limit, the oldest one is deleted.</span></form></div>
    <div class="card"><h2>CurseForge</h2>
      <p class="muted small">The add-on store uses CurseForge for Java and Bedrock once you add an API key. It's free:
        sign in at <a href="https://console.curseforge.com/" target="_blank" rel="noopener">console.curseforge.com</a>, open <b>API keys</b> and copy your key.</p>
      <div class="note ${st.curseforge_key_set ? "" : "warn"} small">${st.curseforge_key_set ? (st.curseforge_key_from_env ? "A key is set with the CURSEFORGE_API_KEY setting in Docker." : "A key is saved. It's never shown again here.") : "No key yet, so CurseForge is off in the store."}</div>
      <form class="row" id="cf"><input name="key" type="password" autocomplete="off" placeholder="Paste your CurseForge API key" class="grow" style="width:auto">
        <button class="btn-primary">Save key</button>${st.curseforge_key_set && !st.curseforge_key_from_env ? `<button type="button" class="btn-red" id="cf-rm">Remove key</button>` : ""}</form></div>
    <div class="card"><div class="card-head"><h2>Bedrock add-on catalog</h2><div class="row"><button class="btn-sm" id="c-add">Add add-on</button><button class="btn-primary btn-sm" id="c-save">Save</button></div></div>
      <p class="muted small">Each entry is a public GitHub repo. Installing it from the store downloads the .mcaddon or .mcpack from the repo's newest release.</p>
      <table><thead><tr><th>Name</th><th>Description</th><th>GitHub repo (owner/repo)</th><th></th></tr></thead><tbody id="cat">${st.bedrock_catalog.map(catRow).join("")}</tbody></table></div>`);
  $("#crumb").textContent = "Panel settings";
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
  if ($("#cf-rm")) $("#cf-rm").onclick = async () => {
    if (!(await confirmBox("Remove the CurseForge key?", "CurseForge will be off in the add-on store until you add a key again.", "Remove"))) return;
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
const catRow = (c) => `<tr><td><input class="n" value="${esc(c.name)}"></td><td><input class="d" value="${esc(c.description)}"></td><td><input class="r mono" value="${esc(c.repo)}" placeholder="owner/repo"></td><td class="actions"><button class="btn-sm" data-crm>&times;</button></td></tr>`;

// ---------- account ----------
async function pageAccount() {
  await shell("account", `<div class="card" style="max-width:480px"><h2>Change your password</h2><form id="pw">
    <label><span>Current password</span><input name="current" type="password" autocomplete="current-password" required></label>
    <label><span>New password</span><input name="new" type="password" autocomplete="new-password" minlength="8" required></label>
    <label><span>New password again</span><input name="new2" type="password" autocomplete="new-password" minlength="8" required></label>
    <button class="btn-primary">Change password</button></form></div>`);
  $("#crumb").textContent = "My account";
  $("#pw").onsubmit = async (e) => {
    e.preventDefault();
    const f = e.target;
    if (f.new.value !== f.new2.value) return toast("The new passwords don't match", true);
    if (await run(() => api("POST", "/me/password", { current: f.current.value, new: f.new.value }), "Password changed")) f.reset();
  };
}
