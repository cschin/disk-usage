// Disk Map page script. Plain JS, no eval, no inline handlers, no layout:
// Rust renders every view and htmx (vendored 4.0.2) swaps them in on click.
// This file adds Esc, the tooltip, the right-click menu and toasts.
// Actions go to Rust by id, never by path, and never through htmx.
"use strict";
(() => {
  const body = document.body;
  const snap = body.dataset.snap || "";
  const isApp = body.dataset.mode === "app";
  const $ = (id) => document.getElementById(id);

  function send(msg) {
    const s = JSON.stringify(msg);
    if (isApp && window.ipc) { window.ipc.postMessage(s); return; }
    fetch("/act", { method: "POST", headers: { "Content-Type": "application/json", "X-DU": "1" }, body: s })
      .then((r) => r.text().then((t) => toast(t)))
      .catch(() => toast("request failed"));
  }

  document.addEventListener("securitypolicyviolation", (e) => {
    send({ act: "csp_violation", detail: String(e.violatedDirective + " " + e.blockedURI).slice(0, 300) });
  });

  let toastTimer = 0;
  function toast(text) {
    const t = $("toast");
    if (!t || !text) return;
    t.textContent = text;
    t.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { t.hidden = true; }, 2600);
  }

  // Zoom on click is htmx (hx-get on each tile and crumb). Error replies are
  // never swapped (noSwap 4xx/5xx in the meta config); a stale snapshot reloads.
  document.addEventListener("htmx:response:error", (e) => {
    const r = e.detail && e.detail.ctx && e.detail.ctx.response;
    if (r && r.status === 409) { toast("The snapshot changed: reloading"); location.reload(); }
  });
  document.addEventListener("htmx:before:request", () => hideMenu());

  // Esc goes up: the same view URL a tile would fetch.
  function up(id) {
    if (!id || !window.htmx) return;
    const url = "/view/" + encodeURIComponent(id) + "?snap=" + encodeURIComponent(snap);
    htmx.ajax("GET", url, { target: "#map", swap: "innerHTML" });
  }

  document.addEventListener("click", (e) => {
    const cmd = e.target.closest("[data-cmd]");
    if (cmd) { send({ act: cmd.dataset.cmd }); return; }
    const item = e.target.closest("#menu [data-act]");
    if (item) { send({ act: item.dataset.act, id: item.dataset.id, snap }); hideMenu(); return; }
    hideMenu();
  });

  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    const m = $("menu");
    if (m && !m.hidden) { hideMenu(); return; }
    const v = document.querySelector("#map .view");
    if (v && v.dataset.up) up(v.dataset.up);
  });

  // Right-click menu, built from data-acts (rendered by Rust).
  const LABELS = {
    terminal: "Open Terminal here", finder: "Show in Finder",
    copy_path: "Copy path", copy_cd: "Copy cd command",
    measure_deeper: "Measure deeper here",
  };
  const APP_ONLY = { measure_deeper: true };
  function hideMenu() { const m = $("menu"); if (m) m.hidden = true; }
  document.addEventListener("contextmenu", (e) => {
    const el = e.target.closest("[data-acts]");
    if (!el) return;
    e.preventDefault();
    const m = $("menu");
    m.replaceChildren();
    for (const a of el.dataset.acts.split(" ")) {
      if (!LABELS[a] || (APP_ONLY[a] && !isApp)) continue;
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = LABELS[a];
      b.dataset.act = a;
      b.dataset.id = el.dataset.id;
      m.append(b);
    }
    m.hidden = false;
    const x = Math.min(e.clientX, innerWidth - m.offsetWidth - 8);
    const y = Math.min(e.clientY, innerHeight - m.offsetHeight - 8);
    m.style.left = x + "px";
    m.style.top = y + "px";
  });

  // Tooltip.
  document.addEventListener("mousemove", (e) => {
    const t = $("tip");
    if (!t) return;
    const el = e.target.closest("[data-tip]");
    if (!el) { t.hidden = true; return; }
    t.textContent = el.dataset.tip;
    t.hidden = false;
    t.style.left = Math.min(e.clientX + 14, innerWidth - t.offsetWidth - 8) + "px";
    t.style.top = Math.min(e.clientY + 14, innerHeight - t.offsetHeight - 8) + "px";
  });

  // Called by the app (Rust) with JSON-encoded data only.
  window.__du = {
    progress(p) {
      const el = $("progress");
      if (el) el.textContent = p.text || "";
      const c = $("cancel"), m = $("measure");
      if (c) c.hidden = !p.running;
      if (m) m.disabled = !!p.running;
    },
    toast,
  };
})();
