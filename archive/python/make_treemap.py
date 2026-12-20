"""Write a self-contained disk-usage treemap page (no network, nothing loaded from elsewhere) from measure_tree.py's
JSON. Cleanup candidates come from the measurement's generic rules; your own notes on places, if any, from
notes.json beside this script: {"~/Sandbox/project": "what it is, whether to keep it", ...}.

    python make_treemap.py disk_tree.json OUT.html

A right-click on a tile (or the >_ button of a table row or of the path above the map) gives a menu for that place.
Opened as a file, the page can only copy the path or a cd command: a page cannot start a program. Shown by serve.py
(view.sh), which hands the page a key (DU_TOKEN), the menu also opens a terminal there and shows the item in Finder.
"""
import json, os, sys

data = json.load(open(sys.argv[1]))
out_path = sys.argv[2]
HOME = data["home_dir"]
notes_file = os.path.join(os.path.dirname(os.path.abspath(__file__)), "notes.json")
NOTES = json.load(open(notes_file)) if os.path.exists(notes_file) else {}
used = data["total"] - data["free"]
home = data["home"]


def short(p):
    return "~" + p[len(HOME):] if p.startswith(HOME) else p


def place(node, path):
    """Where the menu acts for an entry: "at" is the folder a terminal opens in, "file" the entry itself when it is
    a file (the terminal then opens in the folder it sits in)."""
    full = HOME + path[1:] if path.startswith("~") else path
    if os.path.isdir(full):
        node["at"] = path
    else:
        node["at"], node["file"] = os.path.dirname(path), path


def tag(node, path):
    node["path"] = path
    place(node, path)
    if path in NOTES:
        node["note"] = NOTES[path]
    for k in node.get("children", []):
        if k["name"] != "(smaller items)":
            tag(k, f"{path}/{k['name']}")
        else:
            k["at"] = path      # the folder whose small items these are


kids, folded = [], 0
for c in home.get("children", []):
    if c["name"] == "(smaller items)":
        folded += c["size"]
        continue
    tag(c, f"~/{c['name']}")
    kids.append(c)
rest = home["size"] - sum(k["size"] for k in kids)
if rest > 0:
    kids.append({"name": "other home folders", "size": rest, "path": "~ (each under 1 GB)", "at": "~"})
system_rest = used - home["size"] - data["applications"] - data["homebrew"]
kids += [
    {"name": "/Applications", "size": data["applications"], "path": "/Applications", "at": "/Applications"},
    {"name": "/opt/homebrew", "size": data["homebrew"], "path": "/opt/homebrew", "at": "/opt/homebrew"},
    {"name": "macOS and other volumes", "size": max(system_rest, 0), "path": "/ (outside the home folder)",
     "note": "The system volumes, swap, and anything outside the home folder, /Applications and Homebrew: the used space minus what was measured."},
]
kids.sort(key=lambda k: -k["size"])
root = {"name": "Used space", "size": used, "path": "/", "children": kids}
cands = [dict(c, path=short(c["path"])) for c in data.get("candidates", [])]
for c in cands:
    place(c, c["path"])
cand_total = sum(c["size"] for c in cands)

page = r"""<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Disk Usage Map</title>
<style>
:root{--bg:#fbfbfa;--surface:#ffffff;--ink:#1d1d1f;--ink2:#55565a;--muted:#86878b;--line:#e3e3e0;--tip:#1d1d1f;--tipink:#fff;--free:#e8e8e5;
 --c0:#0072B2;--c1:#E69F00;--c2:#D55E00;--c3:#009E73;--c4:#CC79A7;--c5:#56B4E9;--c6:#C9B800;--c7:#8E8E8E;}
@media (prefers-color-scheme: dark){:root:not([data-theme="light"]){--bg:#141415;--surface:#1c1c1e;--ink:#f2f2f2;--ink2:#b9b9bd;--muted:#8a8a8f;--line:#2e2e31;--tip:#f2f2f2;--tipink:#141415;--free:#2a2a2d;
 --c0:#3A9AD9;--c1:#F0B43A;--c2:#E8794A;--c3:#2DB88E;--c4:#DC97BF;--c5:#7CC6EF;--c6:#D9CB3B;--c7:#9C9CA0;}}
:root[data-theme="dark"]{--bg:#141415;--surface:#1c1c1e;--ink:#f2f2f2;--ink2:#b9b9bd;--muted:#8a8a8f;--line:#2e2e31;--tip:#f2f2f2;--tipink:#141415;--free:#2a2a2d;
 --c0:#3A9AD9;--c1:#F0B43A;--c2:#E8794A;--c3:#2DB88E;--c4:#DC97BF;--c5:#7CC6EF;--c6:#D9CB3B;--c7:#9C9CA0;}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.45 -apple-system,system-ui,"Segoe UI",sans-serif}
main{max-width:1200px;margin:0 auto;padding:20px 16px 40px}
h1{font-size:22px;margin:0 0 2px}.sub{color:var(--muted);margin:0 0 16px}
.tiles{display:flex;gap:12px;flex-wrap:wrap;margin-bottom:14px}.tile{background:var(--surface);border:1px solid var(--line);border-radius:8px;padding:10px 14px;min-width:150px}
.tile b{display:block;font-size:22px}.tile span{color:var(--ink2);font-size:12px}
.bar{display:flex;height:10px;border-radius:5px;overflow:hidden;background:var(--free);margin:0 0 18px}.bar i{display:block;height:100%}
.controls{display:flex;flex-wrap:wrap;gap:12px;align-items:center;margin:4px 0 8px}
.crumbs button{background:none;border:none;color:var(--c0);cursor:pointer;font:inherit;padding:0}.crumbs span{color:var(--muted);margin:0 4px}.crumbs b{font-weight:600}
label{color:var(--ink2);font-size:13px;cursor:pointer}
#map{position:relative;width:100%;height:560px;background:var(--surface);border:1px solid var(--line);border-radius:8px;overflow:hidden}
.n{position:absolute;overflow:hidden;border:2px solid var(--surface);border-radius:4px;cursor:pointer;color:#fff}
.n .lbl{position:absolute;left:6px;top:4px;right:4px;font-size:12px;line-height:1.25;font-weight:600;text-shadow:0 1px 1px rgba(0,0,0,.35);pointer-events:none;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.n .lbl small{display:block;font-weight:400;opacity:.9}
.n.inner{border-width:1px}
.n.cand::after{content:"";position:absolute;inset:0;background:repeating-linear-gradient(45deg,rgba(255,255,255,.28) 0 3px,transparent 3px 9px);pointer-events:none}
.nocand .n.cand::after{display:none}
.n[data-cat="1"],.n[data-cat="5"],.n[data-cat="6"]{color:#1d1d1f}.n[data-cat="1"] .lbl,.n[data-cat="5"] .lbl,.n[data-cat="6"] .lbl{text-shadow:none}
#tip{position:fixed;pointer-events:none;background:var(--tip);color:var(--tipink);padding:8px 10px;border-radius:6px;font-size:12px;max-width:360px;display:none;z-index:9;box-shadow:0 4px 14px rgba(0,0,0,.25)}
.legend{display:flex;flex-wrap:wrap;gap:10px 16px;margin:10px 0 0;color:var(--ink2);font-size:12px}.legend i{display:inline-block;width:10px;height:10px;border-radius:2px;margin-right:6px;vertical-align:-1px}
h2{font-size:16px;margin:26px 0 4px}.h2sub{color:var(--muted);font-size:13px;margin:0 0 8px}
table{width:100%;border-collapse:collapse;background:var(--surface);border:1px solid var(--line);border-radius:8px;overflow:hidden;font-size:13px}
th,td{text-align:left;padding:6px 10px;border-bottom:1px solid var(--line);vertical-align:top}th{color:var(--ink2);font-weight:500}td.num{text-align:right;white-space:nowrap;font-variant-numeric:tabular-nums}
td.path{font-family:ui-monospace,Menlo,monospace;font-size:12px;word-break:break-all}td.when{white-space:nowrap;color:var(--ink2)}
.go{background:none;border:1px solid var(--line);border-radius:5px;color:var(--ink2);font:11px ui-monospace,Menlo,monospace;padding:1px 6px;margin-left:8px;cursor:pointer;vertical-align:1px}
.go:hover,.go:focus-visible{color:var(--ink);border-color:var(--muted);outline:none}
#menu{position:fixed;display:none;z-index:10;min-width:230px;max-width:440px;background:var(--surface);color:var(--ink);border:1px solid var(--line);border-radius:8px;box-shadow:0 8px 24px rgba(0,0,0,.22);padding:4px;font-size:13px}
#menu .where{padding:6px 10px 5px;color:var(--ink2);font:12px ui-monospace,Menlo,monospace;word-break:break-all;border-bottom:1px solid var(--line);margin-bottom:4px}
#menu .where small{display:block;font:12px -apple-system,system-ui,sans-serif;color:var(--muted);margin-top:2px}
#menu button{display:block;width:100%;text-align:left;background:none;border:none;color:inherit;font:inherit;padding:6px 10px;border-radius:5px;cursor:pointer}
#menu button:hover,#menu button:focus-visible{background:var(--free);outline:none}
#menu .hint{padding:6px 10px;color:var(--muted);font-size:12px;border-top:1px solid var(--line);margin-top:4px}
#toast{position:fixed;left:50%;bottom:24px;transform:translateX(-50%);background:var(--tip);color:var(--tipink);padding:8px 14px;border-radius:6px;font-size:13px;display:none;z-index:11;max-width:80vw;word-break:break-all;box-shadow:0 4px 14px rgba(0,0,0,.25)}
#toast.bad{background:#b3261e;color:#fff}
@media (max-width:640px){#map{height:420px}.tile{min-width:calc(50% - 6px)}th:nth-child(4),td:nth-child(4){display:none}}
</style></head><body><main>
<h1>Disk usage</h1><p class="sub" id="sub"></p>
<div class="tiles" id="tiles"></div><div class="bar" id="bar" title="used and free space"></div>
<div class="controls"><div class="crumbs" id="crumbs"></div><label><input type="checkbox" id="cand" checked> stripe what can usually be removed</label></div>
<div id="map" role="img" aria-label="Treemap of disk usage"></div>
<div class="legend" id="legend"></div>
<h2>What can usually be removed</h2>
<p class="h2sub" id="candsub"></p>
<table><thead><tr><th>Where</th><th>Size</th><th>Kind</th><th>Last changed</th></tr></thead><tbody id="cands"></tbody></table>
<h2>Largest items</h2>
<table><thead><tr><th>Where</th><th>Size</th><th>Share of used</th><th>Last changed</th></tr></thead><tbody id="rows"></tbody></table>
</main><div id="tip"></div><div id="menu" role="menu"></div><div id="toast" role="status"></div>
<script>
const D = __DATA__;
const GB = 1073741824;
const fmt = b => b >= 1000*GB ? (b/1099511627776).toFixed(2)+" TB" : b >= 10*GB ? (b/GB).toFixed(0)+" GB" : b >= GB ? (b/GB).toFixed(1)+" GB" : (b/1048576).toFixed(0)+" MB";
const pct = b => (100*b/D.root.size).toFixed(1)+"%";
const day = t => t ? new Date(t*1000).toISOString().slice(0,10) : "";
const esc = s => String(s).replace(/[&<>"]/g, c => ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;"}[c]));
// What the menu of a place can do. A page opened as a file cannot start a program, so the terminal and Finder go
// through the viewer (serve.py), which serves this page and sets DU_TOKEN; without it the menu copies instead.
const TOKEN = window.DU_TOKEN || null;
document.getElementById("sub").textContent = "Measured "+D.date+" on this Mac. Click a tile to look inside it. "
  + (TOKEN ? "Right-click a tile for a terminal there, Finder, or its path. " : "Right-click a tile to copy its path or a cd command (run view.sh to open terminals from the page). ")
  + "Striped: mostly build output, caches, downloads, downloaded models or leftovers, which can usually be removed or made again.";
const abs = p => p === "~" ? D.homeDir : p.startsWith("~/") ? D.homeDir + p.slice(1) : p;
const shq = s => "'" + s.replace(/'/g, "'\\''") + "'";
const menu = document.getElementById("menu"), toastEl = document.getElementById("toast");
let toastTimer = 0;
function toast(msg, bad) { toastEl.textContent = msg; toastEl.className = bad ? "bad" : ""; toastEl.style.display = "block";
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { toastEl.style.display = "none"; }, bad ? 7000 : 2600); }
async function copy(text, said) {
  try { await navigator.clipboard.writeText(text); }
  catch (e) { const ta = document.createElement("textarea"); ta.value = text; ta.style.position = "fixed"; ta.style.opacity = "0";
    document.body.appendChild(ta); ta.select(); const ok = document.execCommand("copy"); ta.remove();
    if (!ok) return toast("Could not copy: " + text, true); }
  toast(said);
}
async function act(what, n) {
  const dir = abs(n.at), own = abs(n.file || n.at);
  if (what === "path") return copy(own, "Path copied");
  if (what === "cd") return copy("cd " + shq(dir), "Copied: paste it in a terminal");
  try {
    const r = await fetch("/act", { method: "POST", headers: { "Content-Type": "application/json", "X-DU-Token": TOKEN },
      body: JSON.stringify({ what, path: what === "terminal" ? dir : own }) });
    const j = await r.json(); toast(j.ok ? j.said : j.error, !j.ok);
  } catch (e) { toast("The viewer has stopped: run view.sh again, or use Copy cd command", true); }
}
function openMenu(e, n) {
  if (!n.at) return;                     // nowhere to go (the system's share): the browser's own menu stays
  e.preventDefault(); e.stopPropagation(); tip.style.display = "none";
  menu.innerHTML = `<div class="where">${esc(n.file || n.at)}${n.file ? "<small>a file: the terminal opens in the folder it is in</small>" : ""}</div>`;
  const items = (TOKEN ? [["terminal", "Open terminal here"], ["finder", "Show in Finder"]] : []).concat([["cd", "Copy cd command"], ["path", "Copy path"]]);
  for (const [what, label] of items) { const b = document.createElement("button"); b.type = "button"; b.setAttribute("role", "menuitem");
    b.textContent = label; b.onclick = () => { closeMenu(); act(what, n); }; menu.appendChild(b); }
  if (!TOKEN) menu.insertAdjacentHTML("beforeend", `<div class="hint">This page is open as a file, and a file cannot start a terminal. Run view.sh, beside the page, to open terminals from here.</div>`);
  menu.style.display = "block";
  menu.style.left = Math.max(8, Math.min(e.clientX, innerWidth - menu.offsetWidth - 8)) + "px";
  menu.style.top = Math.max(8, Math.min(e.clientY, innerHeight - menu.offsetHeight - 8)) + "px";
  menu.querySelector("button").focus();
}
function closeMenu() { menu.style.display = "none"; }
addEventListener("mousedown", e => { if (!menu.contains(e.target)) closeMenu(); }, true);
addEventListener("keydown", e => { if (e.key === "Escape") closeMenu(); });
addEventListener("scroll", closeMenu, true); addEventListener("blur", closeMenu);
function goBtn(n) { const b = document.createElement("button"); b.type = "button"; b.className = "go"; b.textContent = ">_";
  b.title = "Terminal, Finder or path for this place"; b.setAttribute("aria-label", "Actions for " + (n.file || n.at));
  b.onclick = e => openMenu(e, n); return b; }
const t = document.getElementById("tiles");
[["Disk", D.total],["Used", D.root.size],["Free", D.free],["Home folder", D.home],["Can usually be removed", D.candTotal]].forEach(([k,v]) => { t.insertAdjacentHTML("beforeend", `<div class="tile"><b>${fmt(v)}</b><span>${k}${k==="Free"?" ("+(100*v/D.total).toFixed(0)+"% of the disk)":""}</span></div>`); });
// one colour per kind of place, fixed by what the place is, never by its rank
const CATS = [["Sandbox", 0, ["Sandbox"]], ["Downloads", 1, ["Downloads"]], ["Local models (.ollama)", 2, [".ollama"]],
  ["Caches (.cache)", 3, [".cache"]], ["Library", 4, ["Library"]], ["Applications and Homebrew", 5, ["/Applications", "/opt/homebrew"]],
  ["Other home folders", 6, null], ["macOS and other volumes", 7, ["macOS and other volumes"]]];
const catOf = name => CATS.find(c => c[2] && c[2].includes(name)) || CATS[6];
const colorOf = name => `var(--c${catOf(name)[1]})`;
const bar = document.getElementById("bar");
D.root.children.forEach(c => { bar.insertAdjacentHTML("beforeend", `<i style="width:${100*c.size/D.total}%;background:${colorOf(c.name)}" title="${esc(c.path)}: ${fmt(c.size)}"></i>`); });
const lg = document.getElementById("legend");
CATS.forEach(c => { const sum = D.root.children.filter(k => catOf(k.name) === c).reduce((a, k) => a + k.size, 0);
  if (sum) lg.insertAdjacentHTML("beforeend", `<span><i style="background:var(--c${c[1]})"></i>${c[0]} ${fmt(sum)}</span>`); });
lg.insertAdjacentHTML("beforeend", `<span><i style="background:repeating-linear-gradient(45deg,#999 0 2px,transparent 2px 5px);border:1px solid #999"></i>mostly removable</span>`);
const striped = n => !!n.kind || (n.cand || 0) >= 0.5 * n.size;

function squarify(items, x, y, w, h) {
  const total = items.reduce((s, it) => s + it.size, 0); if (!total || w <= 0 || h <= 0) return [];
  const scale = w * h / total, out = [];
  let rest = items.map(it => ({ it, a: it.size * scale })).filter(r => r.a > 0);
  while (rest.length) {
    const short = Math.min(w, h); let row = [rest[0]], best = worst(row, short), i = 1;
    while (i < rest.length) { const nr = row.concat(rest[i]), wv = worst(nr, short); if (wv > best) break; row = nr; best = wv; i++; }
    const sum = row.reduce((s, r) => s + r.a, 0), thick = sum / short;
    let off = 0;
    for (const r of row) { const len = r.a / thick;
      if (w >= h) out.push({ it: r.it, x: x, y: y + off, w: thick, h: len }); else out.push({ it: r.it, x: x + off, y: y, w: len, h: thick });
      off += len; }
    if (w >= h) { x += thick; w -= thick; } else { y += thick; h -= thick; }
    rest = rest.slice(row.length);
  }
  return out;
}
function worst(row, side) { const s = row.reduce((a, r) => a + r.a, 0), mx = Math.max(...row.map(r => r.a)), mn = Math.min(...row.map(r => r.a)); return Math.max(side*side*mx/(s*s), s*s/(side*side*mn)); }

let stack = [D.root];
const map = document.getElementById("map"), tip = document.getElementById("tip");
function topGroup(node) { for (const g of D.root.children) { if (g === node || contains(g, node)) return g.name; } return "macOS and other volumes"; }
function contains(a, b) { return (a.children || []).some(c => c === b || contains(c, b)); }
function draw() {
  const cur = stack[stack.length - 1];
  map.innerHTML = "";
  const W = map.clientWidth, H = map.clientHeight;
  const kids = (cur.children || [{ ...cur, children: undefined }]).slice().sort((a, b) => b.size - a.size);
  for (const r of squarify(kids, 0, 0, W, H)) {
    const n = r.it, group = cur === D.root ? n.name : topGroup(cur);
    const el = document.createElement("div"); el.className = "n" + (striped(n) ? " cand" : "");
    el.dataset.cat = catOf(group)[1];
    Object.assign(el.style, { left: r.x+"px", top: r.y+"px", width: r.w+"px", height: r.h+"px", background: colorOf(group) });
    if (r.w > 46 && r.h > 22) el.innerHTML = `<div class="lbl">${esc(n.name)}${r.h > 38 ? `<small>${fmt(n.size)}</small>` : ""}</div>`;
    if (n.children && r.w > 120 && r.h > 80) {
      for (const q of squarify(n.children.slice().sort((a,b)=>b.size-a.size), 3, 40, r.w - 6, r.h - 43)) {
        const c = document.createElement("div"); c.className = "n inner" + (striped(q.it) ? " cand" : "");
        c.dataset.cat = el.dataset.cat;
        Object.assign(c.style, { left: q.x+"px", top: q.y+"px", width: q.w+"px", height: q.h+"px", background: "rgba(255,255,255,.16)", borderColor: "rgba(255,255,255,.35)" });
        if (q.w > 54 && q.h > 18) c.innerHTML = `<div class="lbl" style="font-weight:500">${esc(q.it.name)}${q.h > 34 ? `<small>${fmt(q.it.size)}</small>` : ""}</div>`;
        hover(c, q.it); c.addEventListener("click", e => { e.stopPropagation(); zoom(n, q.it); });
        c.addEventListener("contextmenu", e => openMenu(e, q.it));
        el.appendChild(c);
      }
    }
    hover(el, n); el.addEventListener("click", () => zoom(n));
    el.addEventListener("contextmenu", e => openMenu(e, n));
    map.appendChild(el);
  }
  const cr = document.getElementById("crumbs"); cr.innerHTML = "";
  stack.forEach((s, i) => {
    if (i) cr.insertAdjacentHTML("beforeend", "<span>›</span>");
    if (i < stack.length - 1) { const b = document.createElement("button"); b.textContent = s.name; b.onclick = () => { stack = stack.slice(0, i + 1); draw(); }; cr.appendChild(b); }
    else { cr.insertAdjacentHTML("beforeend", `<b>${esc(s.name)}</b> <span>${fmt(s.size)}</span>`); if (s.at) cr.appendChild(goBtn(s)); }
  });
}
function zoom(n, inner) { if (n.children) { stack.push(n); if (inner && inner.children) stack.push(inner); draw(); } }
function hover(el, n) {
  el.addEventListener("mousemove", e => { e.stopPropagation();
    const c = n.cand || 0;
    tip.innerHTML = `<b>${esc(n.path || n.name)}</b><br>${fmt(n.size)} · ${pct(n.size)} of used space`
      + (n.mtime ? `<br>last changed ${day(n.mtime)}` : "")
      + (n.kind ? `<br>${esc(n.kind)}: can usually be removed` : c >= 256*1048576 ? `<br>${fmt(c)} of it can usually be removed (build output, caches, downloads, models, leftovers)` : "")
      + (n.note ? `<br>${esc(n.note)}` : "");
    tip.style.display = "block"; const x = Math.min(e.clientX + 14, innerWidth - tip.offsetWidth - 8), y = Math.min(e.clientY + 14, innerHeight - tip.offsetHeight - 8);
    tip.style.left = x + "px"; tip.style.top = y + "px"; });
  el.addEventListener("mouseleave", () => tip.style.display = "none");
}
document.getElementById("cand").addEventListener("change", e => document.body.classList.toggle("nocand", !e.target.checked));
addEventListener("resize", draw);
draw();
document.getElementById("candsub").textContent = `${D.cands.length} found, ${fmt(D.candTotal)} in all, each of 100 MB or more, by rule: build output (Rust target/, folders marked CACHEDIR.TAG), caches (__pycache__, node_modules and the like; everything directly under ~/.cache and ~/Library/Caches), downloads and downloaded models, unfinished downloads and git packs, virtual-machine disk images. A rule says what it usually is, not that you no longer need it.`;
const cb = document.getElementById("cands");
D.cands.slice(0, 60).forEach(c => { cb.insertAdjacentHTML("beforeend", `<tr><td class="path">${esc(c.path)}</td><td class="num">${fmt(c.size)}</td><td>${esc(c.kind)}</td><td class="when">${day(c.mtime)}</td></tr>`);
  cb.lastElementChild.firstElementChild.appendChild(goBtn(c)); });
const leaves = [];
(function walk(n, depth) { if (n.name === "(smaller items)") return; if (!n.children || depth >= 3) { leaves.push(n); return; } n.children.forEach(c => walk(c, depth + 1)); })(D.root, 0);
leaves.sort((a, b) => b.size - a.size);
const rows = document.getElementById("rows");
leaves.slice(0, 30).forEach(n => { rows.insertAdjacentHTML("beforeend", `<tr><td class="path">${esc(n.path || n.name)}${n.note ? `<br><span style="font-family:inherit;color:var(--ink2)">${esc(n.note)}</span>` : ""}</td><td class="num">${fmt(n.size)}</td><td class="num">${pct(n.size)}</td><td class="when">${day(n.mtime)}</td></tr>`);
  const td = rows.lastElementChild.firstElementChild; if (n.at) td.insertBefore(goBtn(n), td.querySelector("br")); });
</script></body></html>"""

payload = {"date": data["date"], "total": data["total"], "free": data["free"], "home": home["size"], "root": root,
           "homeDir": HOME,
           "cands": cands, "candTotal": cand_total}
tmp = f"{out_path}.tmp-{os.getpid()}"
with open(tmp, "w") as f:
    f.write(page.replace("__DATA__", json.dumps(payload)))
os.replace(tmp, out_path)
print("wrote", out_path, f"used {used / (1 << 30):.0f} GiB, free {data['free'] / (1 << 30):.0f} GiB, {len(cands)} candidates ({cand_total / (1 << 30):.0f} GiB)")
