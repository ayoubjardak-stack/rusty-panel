// Runs before an extension's main.js and gives it `panel`. Everything an extension can do goes
// through host.call, and the panel checks each call against what the owner allowed.
(function (host) {
  "use strict";
  const { parse, stringify } = JSON;
  const info = parse(host.info());
  const now = () => Date.now();

  class PanelError extends Error {
    constructor(message) { super(message); this.name = "PanelError"; }
  }
  const call = (fn, args) => {
    const r = parse(host.call(fn, stringify(args)));
    if (r.err !== undefined) throw new PanelError(r.err);
    return r.ok;
  };

  // ---- log ----
  const show = (v) => {
    if (typeof v === "string") return v;
    if (v instanceof Error) return `${v.name}: ${v.message}${v.stack ? "\n" + v.stack.trimEnd() : ""}`;
    try { const s = stringify(v); return s === undefined ? String(v) : s; } catch { return String(v); }
  };
  const log = (level) => (...a) => host.send(stringify({ t: "log", level, text: a.map(show).join(" ").slice(0, 2000) }));
  const fail = (what, e) => log("error")(`${what}: ${show(e)}`);
  const console = Object.freeze({ log: log("info"), info: log("info"), debug: log("info"), warn: log("warn"), error: log("error") });

  // ---- events ----
  const EVENTS = { start: "servers.read", stop: "servers.read", crash: "servers.read", backup: "servers.read", install: "servers.read", join: "servers.read", leave: "servers.read", chat: "console.read", console: "console.read" };
  const handlers = new Map();
  const on = (name, fn) => {
    if (!Object.hasOwn(EVENTS, name)) throw new PanelError(`There is no event "${name}". Events: ${Object.keys(EVENTS).join(", ")}`);
    if (typeof fn !== "function") throw new PanelError("panel.on needs a function");
    if (!info.granted.includes(EVENTS[name])) throw new PanelError(`The "${name}" event needs the ${EVENTS[name]} permission`);
    if (!handlers.has(name)) { handlers.set(name, []); host.send(stringify({ t: "sub", name })); }
    handlers.get(name).push(fn);
  };

  // ---- timers ----
  const timers = new Map();
  let nextTimer = 1;
  const addTimer = (ms, repeat, fn, min) => {
    if (typeof fn !== "function") throw new PanelError("A timer needs a function");
    if (timers.size >= 100) throw new PanelError("An extension can have 100 timers at most");
    ms = Math.max(min, Number(ms) || 0);
    const id = nextTimer++;
    timers.set(id, { due: now() + ms, every: repeat ? ms : 0, fn });
    return id;
  };
  const cancel = (id) => { timers.delete(id); };

  // ---- the extension's page ----
  const pageHandlers = new Map();

  const panel = {
    info: { id: info.id, name: info.name, version: info.version, panel: info.panel, permissions: info.granted },
    settings: info.settings,
    log: log("info"),
    on,
    every: (seconds, fn) => addTimer(Number(seconds) * 1000, true, fn, 1000),
    after: (seconds, fn) => addTimer(Number(seconds) * 1000, false, fn, 0),
    cancel,
    storage: {
      get: (key, fallback) => { const v = call("storage.get", { key: String(key) }); return v === null ? (fallback === undefined ? null : fallback) : v; },
      set: (key, value) => { call("storage.set", { key: String(key), value: value === undefined ? null : value }); },
      remove: (key) => { call("storage.remove", { key: String(key) }); },
      keys: () => call("storage.keys", {}),
    },
    servers: {
      list: () => call("servers.list", {}),
      get: (id) => call("servers.get", { id: String(id) }),
      command: (id, command) => { call("servers.command", { id: String(id), command: String(command) }); },
      console: (id, lines) => call("servers.console", { id: String(id), lines: lines === undefined ? 100 : Number(lines) }),
      start: (id) => { call("servers.power", { id: String(id), action: "start" }); },
      stop: (id) => { call("servers.power", { id: String(id), action: "stop" }); },
      restart: (id) => { call("servers.power", { id: String(id), action: "restart" }); },
      backup: (id) => { call("servers.backup", { id: String(id) }); },
      files: (id, path) => call("servers.files", { id: String(id), path: String(path ?? "") }),
      readFile: (id, path) => call("servers.readFile", { id: String(id), path: String(path) }),
    },
    fetch: (url, options = {}) => {
      const o = options || {};
      const headers = { ...(o.headers || {}) };
      let body = o.body;
      if (body !== undefined && body !== null && typeof body !== "string") {
        body = stringify(body);
        if (!Object.keys(headers).some((h) => h.toLowerCase() === "content-type")) headers["Content-Type"] = "application/json";
      }
      const r = call("fetch", { url: String(url), method: String(o.method || "GET").toUpperCase(), headers, body: body ?? null });
      return { status: r.status, ok: r.status >= 200 && r.status < 300, headers: r.headers, text: r.text, json: () => parse(r.text) };
    },
    page: {
      on: (name, fn) => {
        if (typeof fn !== "function") throw new PanelError("panel.page.on needs a function");
        pageHandlers.set(String(name), fn);
      },
    },
  };
  for (const k of ["info", "storage", "servers", "page"]) Object.freeze(panel[k]);
  Object.freeze(panel);

  const def = (name, value) => Object.defineProperty(globalThis, name, { value, enumerable: true, writable: false, configurable: false });
  def("panel", panel);
  def("console", console);
  globalThis.setTimeout = (fn, ms, ...a) => addTimer(ms, false, a.length ? () => fn(...a) : fn, 0);
  globalThis.setInterval = (fn, ms, ...a) => addTimer(ms, true, a.length ? () => fn(...a) : fn, 250);
  globalThis.clearTimeout = globalThis.clearInterval = cancel;

  // ---- called by the panel ----
  const guard = (what, fn) => {
    try {
      const r = fn();
      if (r && typeof r.then === "function") r.then(undefined, (e) => fail(what, e));
    } catch (e) { fail(what, e); }
  };
  return {
    event(json) {
      const { name, data } = parse(json);
      for (const fn of handlers.get(name) || []) guard(`Error in the "${name}" event`, () => fn(data));
    },
    page(json) {
      const { n, name, data, user } = parse(json);
      const answer = (o) => host.send(stringify({ t: "res", n, ...o }));
      const fn = pageHandlers.get(name);
      if (!fn) return answer({ err: `The extension has no "${name}" for its page` });
      Promise.resolve().then(() => fn(data, user)).then(
        (ok) => answer({ ok: ok === undefined ? null : ok }),
        (e) => { fail(`Error in "${name}" for the page`, e); answer({ err: e instanceof Error ? e.message : String(e) }); },
      );
    },
    /** Milliseconds until the next timer, or -1. */
    wait() {
      let due = Infinity;
      for (const t of timers.values()) due = Math.min(due, t.due);
      return due === Infinity ? -1 : Math.max(0, due - now());
    },
    tick() {
      const t0 = now();
      for (const [id, t] of timers) {
        if (t.due > t0) continue;
        if (t.every) t.due = Math.max(t.due + t.every, t0); else timers.delete(id);
        guard("Error in a timer", t.fn);
        return;
      }
    },
  };
})
