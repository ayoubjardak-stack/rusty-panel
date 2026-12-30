// Gives an extension's page `panel.call`, `panel.toast` and `panel.user`. The page has no way to
// the panel but these messages, which the panel's own page passes on to the extension.
(() => {
  "use strict";
  const open = new Map();
  let n = 0, tell;
  const user = new Promise((r) => { tell = r; });
  const post = (m) => parent.postMessage({ rustyPanel: 1, ...m }, "*");
  addEventListener("message", (e) => {
    if (e.source !== parent || !e.data || e.data.rustyPanel !== 1) return;
    const m = e.data;
    if (m.t === "hello") return tell(m.user);
    const p = open.get(m.n);
    if (m.t !== "answer" || !p) return;
    open.delete(m.n);
    if (m.err !== undefined) p.no(new Error(m.err)); else p.yes(m.ok);
  });
  const panel = {
    call: (name, data) => new Promise((yes, no) => { open.set(++n, { yes, no }); post({ t: "call", n, name: String(name), data: data === undefined ? null : JSON.parse(JSON.stringify(data)) }); }),
    toast: (text, error = false) => post({ t: "toast", text: String(text), error: !!error }),
    user,
  };
  Object.defineProperty(window, "panel", { value: Object.freeze(panel) });
  const size = () => post({ t: "size", height: Math.ceil(document.documentElement.getBoundingClientRect().height) });
  addEventListener("load", () => { post({ t: "ready" }); size(); new ResizeObserver(size).observe(document.documentElement); });
})();
