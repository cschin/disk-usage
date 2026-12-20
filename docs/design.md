# Disk Map: design

Status: **draft for @security review**, 2026-12-20.
Inputs: the scope agreed in discussion, the @architect review and its spike-1a addendum.
Sections marked **[security: pending]** have not yet been reviewed by @security.

## 1. Goal

Replace the Python disk-usage explorer (`measure_tree.py`, `make_treemap.py`, `serve.py`, `refresh.sh`, `view.sh`) with an all-Rust tool that has two front ends:

- **A full macOS app** (wry + tao), launched from its icon, that measures the home folder itself with live progress and Cancel, and reopens saved snapshots.
- **A local web server** (axum) on 127.0.0.1 only, serving the same page.

The tool stays **read-only**: it measures, shows, and opens a terminal or Finder at a place. It never deletes or changes a file outside its own snapshot folder.

### Out of scope

- Deleting or cleaning anything.
- Static HTML export, remote hosting, WASM.
- Windows and Linux.
- Notarization and distribution beyond this machine.
- Backward compatibility with the Python JSON format.

## 2. Decisions taken

| Topic | Decision | From |
|---|---|---|
| Language | All Rust. Python moves to `archive/python/`; nothing reads from it. | researcher |
| JSON | New format with `schema_version`; no compatibility with `disk_tree.json`. | researcher |
| Walk | Single-threaded, explicit stack, on a worker thread. Parallelism only if timing demands it. | researcher |
| Layout | Treemap computed in Rust; every zoomable view laid out and rendered in advance. | researcher |
| Rendering | maud fragments; htmx where it helps, plain JS otherwise; no WASM. | researcher |
| Web | Local server only. | researcher |
| Crates | Two crates plus `xtask`. | @architect |
| Request handling | One transport-free handler shared by `du://` and axum. | @architect |
| Actions | Page sends a node id, never a path. | discussion, @architect |
| Front-end script | Chosen by spike 1a (section 10). | @architect |

## 3. Workspace

```
Cargo.toml                (workspace)
crates/diskmap-core/      library: walk, rules, snapshot, layout, model, render, actions, handler
  assets/                 page.css, ui.js, htmx.min.js (4.0.2) + htmx.VERSION + htmx.LICENSE
crates/diskmap/           binary: main.rs, app.rs (wry/tao), web.rs (axum, feature "web")
xtask/                    cargo xtask bundle: Info.plist, icon, codesign
archive/python/           the retired Python, for reference only
docs/design.md            this file
```

### Dependencies

- `diskmap-core`: serde, serde_json, maud, libc. Base64 for raw names (small crate or a 30-line encoder).
- `diskmap`: wry, tao; axum and tokio only behind the `web` feature. Arguments with `lexopt` (decided: no dependencies, smaller build than clap). `--help` is hand-written; a test checks every option the parser accepts appears in it. Revisit clap only if the CLI passes ~10 options or gains nested subcommands.
- `xtask`: `png` for icon frames; `iconutil` and `codesign` are system tools.
- **Avoid:** clap, `image`, `jwalk`/`rayon` (for now), any JS build step.

### Command line

| Command | Does |
|---|---|
| `diskmap` (no argument, or launched from Finder) | Opens the app. |
| `diskmap measure [--out FILE]` | Measures and writes a snapshot. |
| `diskmap serve [--snapshot FILE]` | Local web server, 127.0.0.1 only. No option changes the address or port. |

## 4. Measuring (`walk`, `rules`)

### Counting

- Size = `st_blocks × 512`, as `du` counts it.
- **Directories' own blocks are counted** (the Python counted only files). This makes results equal `du -k`.
- Symlinks are not followed; their own blocks are counted, as `du` does.
- A hard-linked inode (`st_nlink > 1`) is counted once, by `(st_dev, st_ino)`. The first path reached gets the bytes; entries are walked in name order, so this is deterministic.
- **One device only**, like `du -x`: entries whose `st_dev` differs from the root's are not entered and are listed as skipped mounts. (The Python never compared `st_dev`.)
- **Skipped by default:** `~/Library/CloudStorage` and `~/Library/Mobile Documents`. Listing File Provider folders can trigger downloads, and their sizes aren't local.
- `/Applications` and `/opt/homebrew` are measured with the same walker; no child processes.

### Tree kept

- Depth: no limit by default; `diskmap measure --depth N` sets one. (The Python kept 4 levels.)
- Kept nodes: size >= 1 GiB by default; `--min-size SIZE` changes it. This cut alone bounds the tree.
- **Collapsed chains (model only):** a folder holding exactly one subfolder and otherwise only a `Rest` under the cut is shown merged with it: one tile labelled `a/b/c`, one view (the chain's end). Esc skips the chain. The breadcrumb keeps every segment, each with its own id and actions. The snapshot stays raw.
- **Measure deeper here (app):** a folder in the home folder is measured again with a 10 MiB cut and grafted into a copy of the snapshot (`snapshot::deepen`). The size change goes up through every ancestor, so sums still hold. Candidates, unreadable places and skips inside it are replaced. The copy gets a new generation (old ids get 409), is saved as a new snapshot file, and the page reopens at the folder (`/?snap=G&view=nN`). The folder records `deeper: {at, min_node}`. A hard link shared with a file outside the folder may count once more than in a full walk.
- **`Rest` invariant:** every node with kept children has a `Rest` child of size `size - sum(kids)`, even if tiny. Children always sum exactly to the parent. (The Python added "(smaller items)" only when >= 256 MiB.) The renderer may hide a `Rest` tile too small to show.

### Cleanup candidates (`rules`)

Same rules as `measure_tree.py`, as pure functions with unit tests:

- **Folders:** model stores (`~/.ollama`, `~/.cache/huggingface`, `~/.lmstudio`, `~/.cache/lm-studio`); `target` containing `debug` or `release`; any folder with `CACHEDIR.TAG`; cache names (`__pycache__`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache`, `node_modules`, `.gradle`, `.next`, `.parcel-cache`, `.tox`, `.nox`); direct children of `~/.cache` and `~/Library/Caches`; direct children of `~/Downloads`.
- **Files:** `tmp_pack_*` under `.git/objects/pack`; unfinished downloads (`.part`, `.part.N`, `.crdownload`, `.download`, `.partial`); VM images >= 1 GiB (`.img`, `.qcow2`, `.vmdk`, `.vdi`, `.sparseimage`, `Docker.raw`); files directly in `~/Downloads`.
- Listed when >= 100 MiB (`CAND_MIN`), at any depth.
- **Disjoint invariant:** nothing inside a candidate is listed again. The "can be removed" total relies on this.

### Errors, progress, cancel

- Every unreadable folder and failed `stat` is recorded with its path and `errno`. The Python dropped both silently.
- A cancel flag (`AtomicBool`) is checked once per folder. A cancelled walk produces no snapshot.
- Progress (folders, files, bytes so far, current path) goes to a callback. The app forwards it through tao's `EventLoopProxy` at most ~10 times a second.

### Totals

- Disk total and free from `statvfs` on the home folder.
- "macOS and other volumes" = `used - home - apps - brew`, clamped at 0. When the clamp fires (APFS clones, shared blocks), the snapshot records it and the page shows a note.

## 5. Snapshot format (`snapshot`)

```json
{
  "schema_version": 2,
  "measured_at": "2026-12-20T14:03:00+01:00",
  "generation": "<random 64-bit hex>",
  "options": { "max_depth": null, "min_node": 1073741824, "min_candidate": 104857600, "one_device": true,
               "skipped_by_rule": ["~/Library/CloudStorage", "~/Library/Mobile Documents"] },
  "volume": { "total": 0, "free": 0 },
  "home_dir": "/Users/...",
  "home": { "name": "...", "name_b64": "(only if not UTF-8)", "size": 0, "cand": 0, "mtime": 0,
            "kind": "(candidate rule, optional)", "node": "dir|file|rest", "children": [],
            "deeper": "(optional) { at, min_node }" },
  "applications": 0, "homebrew": 0, "other_clamped": false,
  "candidates": [ { "path": "...", "path_b64": "(optional)", "size": 0, "kind": "...", "mtime": 0, "is_dir": true } ],
  "unreadable": [ { "path": "...", "path_b64": "(optional)", "errno": 1, "what": "read_dir|stat" } ],
  "skipped_mounts": [ { "path": "..." } ],
  "timing": { "wall_ms": 0, "dirs": 0, "files": 0 }
}
```

- **Non-UTF-8 names:** `name`/`path` hold a lossy display string. `name_b64`/`path_b64` hold the raw bytes, only when they aren't valid UTF-8. Paths are rebuilt with `OsStrExt::from_bytes`.
- Written to a temporary file in the same folder, then renamed.
- Stored in `~/Library/Application Support/Disk Map/snapshots/`, never in the repo.
- On load, an unknown `schema_version` is refused with a clear message. Versions 1 and 2 load; version 2 only adds the optional `deeper` field.

## 6. Model, ids and layout (`model`, `layout`)

### State

- One immutable `Arc<Model>` holds the snapshot, the id table and every rendered view.
- Refresh builds a new `Model` and swaps it into a `RwLock<Arc<Model>>`. Handlers clone the `Arc`; nothing locks while rendering.

### Ids

- One table built at load: `id -> Entry { view: Option<ViewId>, target: Option<ActionTarget { path, is_dir }> }`.
- It covers **tree nodes and candidates**; most candidates have no tree node.
- `Rest` nodes target their parent folder. Synthetic nodes ("Used space", "macOS and other volumes") have no target, so the menu offers no actions on them.
- **Ids are tied to the snapshot:** every request carries `snap=<generation>`. A mismatch returns 409 and the page says "reload".

### Layout

- Squarify, ported from `make_treemap.py`, computed for a **fixed reference box of 1200x560 px**, the current `#map` size.
- Output in **percentages** of that box. `#map` gets CSS `aspect-ratio: 1200/560`, so the browser rescales without distortion. (A unit square stretched to the box would give slivers.)
- Grandchildren nest inside each tile at the current offsets (3 px sides, 40 px top), computed in reference pixels, then converted to percentages.
- **Labels** are shown or hidden by CSS container queries on each tile (`container-type: size`). They replace the JS thresholds (`w > 46 && h > 22`; size line when `h > 38`). No JS runs on resize.
- Narrow screens: one aspect only at first. A second bucket (640x420) is added later if needed.
- Every view is rendered once at load. Expected size: a few hundred tiles in total.

## 7. Rendering and the shared handler (`render`, `handler`)

`handler::handle(&Model, Req { method, path, query, headers }) -> Resp { status, headers, body }`. No GUI, no network: the `du://` handler and axum are thin adapters around it.

| Route | Returns |
|---|---|
| `GET /` | Page shell: header and totals, breadcrumb, `#map` with the root view, candidates table, largest items table. |
| `GET /view/{id}?snap=G` | `#map` fragment and breadcrumb for that view. |
| `GET /cands?sort=size or kind or mtime&snap=G` | Candidate rows, sorted in Rust. |
| `GET /assets/{page.css, ui.js, htmx.min.js, view-G.css}` | Built-in assets, by exact name only. |
| `POST /act` (web only) | An action; see section 8. |

Every response carries:

- `Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'`
- `X-Content-Type-Options: nosniff`
- `Cache-Control: no-store`
- `Referrer-Policy: no-referrer`

Rendering rules:

- All text goes through maud's escaping. No `PreEscaped` on any value that comes from the disk.
- No inline `<script>`, no inline `style=` attributes, no event-handler attributes. Tile positions go in a generated stylesheet per snapshot (`view-G.css`, classes by id), served from `'self'`. Spike 1a confirms this works under the CSP.
- htmx 4.0.2 attributes are only `hx-get`, `hx-target`, `hx-swap` and `hx-trigger="click consume"` (so a nested tile's click does not also fire its host tile), each set on its own element, plus `hx-swap-oob` on the breadcrumb in view fragments. No inheritance, `hx-on`, `hx-vals='js:...'`, `hx-boost` or `hx-push-url`. A test checks every rendered element against this list.
- htmx config, from `<meta name="htmx-config">` only: `history:false`, `includeIndicatorCSS:false`, `mode:"same-origin"`, `noSwap:[204,304,"4xx","5xx"]`. Error replies are never swapped in; `ui.js` reloads on 409. Esc uses `htmx.ajax` on the same `/view/` URL.
- The context menu's actions per tile come from a `data-acts` attribute rendered by Rust from the id table.

Kept from today's page: header and totals, the treemap with zoom and breadcrumb, the candidates table, the largest items table, tooltip, right-click menu, toast.

## 8. Actions

**[security: pending]**

### Common checks (`actions`, transport-free)

1. Look up the id in the current `Model`; an unknown id or a stale `snap` is refused.
2. The entry must have a target.
3. The path must be absolute (it starts with `/`, so `open` can't read it as an option) and contain no NUL. Checked as an invariant.
4. The path must still exist (`symlink_metadata`) and not be a symlink.
5. The path must still resolve to itself (`canonicalize`). Snapshot paths are real paths: `$HOME` is canonicalized before the walk, and the walk never follows symlinks. A parent folder swapped for a symlink since the measure is refused. The same check guards "Measure deeper".
6. **Terminal:** only ever a folder: the path if it is a directory, else its parent. A terminal given a file may run it. A folder whose name ends in an extension a terminal or LaunchServices may treat as something to run (`.command`, `.tool`, `.terminal`, `.app`, shell and script types, bundles and packages: `TERMINAL_UNSAFE_EXT` in `actions.rs`, case-insensitive) is refused; Copy cd still works for it. The list is a denylist. Tried by hand on macOS 27.3 (2026-12-20): `open -b com.apple.Terminal /tmp/x.command` on an empty folder ran nothing and opened no window, so Terminal does not run such a folder but also does not open a shell there. The refusal stays: it gives a clear message where Terminal would otherwise do nothing silently, and it still guards folders with contents and other terminals, which were not tried.
7. **Finder:** `open -R <path>`.
8. `/usr/bin/open` runs with an argument vector, no shell, with a timeout. Tests replace it with a recorder, through a setting that exists only in test builds.

### Terminal choice

- The bundle-id allowlist from `serve.py`: `com.apple.Terminal`, `com.googlecode.iterm2`, `com.cmuxterm.app`.
- An app setting (or `--terminal` in web mode), checked against the allowlist. Default: Terminal. Never taken from the page.

### Copy path, copy `cd` command

- Done in Rust (`pbcopy`, or `NSPasteboard` through objc2). `navigator.clipboard` needs a secure context, and `du://` may not count as one.
- The `cd` command quotes the path for zsh with single quotes (`'` becomes `'\''`).

### App transport (wry)

- Actions travel over `window.ipc.postMessage` only.
- IPC is parsed with serde, `deny_unknown_fields`, a 4 KiB cap, and the action from an enum: `{ "act": "terminal|finder|copy_path|copy_cd|csp_violation", "id": "...", "snap": "..." }`.
- IPC is dropped unless the webview's current URL is `du://`.
- The navigation handler refuses everything except `du://`. New windows are refused.
- Views are fetched with GET only; custom-scheme POST bodies in WKWebView are unreliable.

### Web transport (axum)

Built (`crates/diskmap/src/web.rs`, gate in `crates/diskmap-core/src/web.rs`). **Local only, by decision:** it will never serve other machines.

- Binds `127.0.0.1:0` (constant `BIND`); there is no `--host`/`--bind`/`--port` option, and a test checks the parser refuses them. No IPv6.
- Every request's peer address must be loopback (403 otherwise), behind the bind as a second check.
- Host must be `127.0.0.1:PORT` or `localhost:PORT` (421 otherwise; blocks DNS rebinding). Origin, when present, must match.
- Key: 16 random bytes from `/dev/urandom`, hex (no fallback). The link works once: the first `GET /?k=KEY` sets a cookie `du_k_<port>` holding a separate random session token (`HttpOnly; SameSite=Strict; Path=/`) and redirects (303) to `/`; any later use of the link gets 403 (restart `diskmap serve` for a new one). The key is never a valid cookie. Every later request, assets included, needs the session cookie, compared in constant time. Neither value is written into the page. Browsers send localhost cookies to every port, so the token dies with the server.
- A request repeating `Host`, `Origin`, `Cookie` or `X-DU` is refused (400). Refusals of an action's body use fixed text that never echoes the request. Every response, including errors, redirects and a failed response build, carries the CSP, `nosniff` and `no-store`.
- `POST /act` also needs `X-DU: 1`, a matching Origin, and a JSON body of at most 4 KiB, of the same shape as IPC. Only `terminal`, `finder`, `copy_path`, `copy_cd` and `csp_violation` are accepted; measuring is app-only (400).
- Prints the link; it does not open a browser (the link holds the key, and `open URL` would put it in the process list).
- The terminal is Terminal (`com.apple.Terminal`); a `--terminal` option is not built.

## 9. The app (`app.rs`) and the bundle (`xtask`)

### Behaviour

- On launch it loads the newest snapshot. With none, it shows an empty state with "Measure now".
- Menu: **Refresh** (Cmd-R; progress bar with Cancel), **Open Snapshot...**, **Reveal Snapshots Folder**, a **Terminal** submenu (allowlisted apps), and the standard Quit.
- After a measure, a panel lists unreadable folders and skipped mounts. A button opens `x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles`.
- Snapshot retention: the last 10 are kept. Older ones are deleted, only files the app wrote, only in its own folder.

### Bundle (`cargo xtask bundle`)

- Layout: `Disk Map.app/Contents/{Info.plist, MacOS/diskmap, Resources/AppIcon.icns}`.
- `Info.plist`: `CFBundleIdentifier`, `CFBundleName`, version from `Cargo.toml`, `LSMinimumSystemVersion`, `NSHighResolutionCapable`, `NSDesktopFolderUsageDescription`, `NSDocumentsFolderUsageDescription`, `NSDownloadsFolderUsageDescription`.
- Icon: Rust draws a treemap-style image at every `iconset` size (16-1024 px, @1x and @2x), written with `png`. `iconutil -c icns` packs them.
- **Signing [security: pending]:** a stable identity (a self-signed certificate in the login keychain, or Apple Development) with a fixed bundle id, so Full Disk Access survives rebuilds. Ad hoc signing only as a fallback, with its cost written down. Spike 1b confirms.
- Install: copy to `~/Applications/` by hand; `xtask` doesn't install.

## 10. Spikes (phase 1, thrown away after)

### 1a. Front end over `du://` and axum

Three options, each run in the app and in a small axum server, under the CSP of section 7: **six runs**.

| Option | What |
|---|---|
| A | Plain `fetch` + `replaceChildren` in `ui.js` (baseline). |
| B | Latest stable htmx 2.x. |
| C | Latest htmx release overall; confirm whether it is stable. |

Each run must pass:

1. **No CSP violations.** `ui.js` listens for `securitypolicyviolation` and reports each one to Rust (IPC, or a log route in web mode). Any report fails the run.
2. **No `unsafe-inline`, no `unsafe-eval`.** Config only through `<meta name="htmx-config">`. For 2.x: `includeIndicatorStyles:false`, `allowEval:false`, `allowScriptTags:false`, `selfRequestsOnly:true`. For C, find and record the equivalents.
3. **Swap works:** `GET /view/N` replaces `#map` and the breadcrumb; Esc goes up.
4. **History off:** `historyEnabled:false`, `historyCacheSize:0` (or C's equivalent); no `hx-push-url`; `localStorage` empty after clicking around.
5. **Records:** the exact version and GitHub release tag URL, sha256, size in bytes, licence, and lines of our own JS needed.

It also settles whether the per-snapshot stylesheet works under `style-src 'self'`, and whether XHR and `fetch` to `du://` are same-origin in WKWebView.

**Result (2026-12-20, `scratch/spike-1a-results.jsonl`):** C (htmx 4.0.2, stable) chosen. A passed in app and web; C passed in web with no CSP violations; B failed in both (it left `htmx-current-path-for-history` in sessionStorage). C's app run reported that same key, but the app run shares one origin and ran B just before C, and 4.0.2's source never mentions sessionStorage or localStorage, so the key was left by B. C's swap, breadcrumb and Esc steps all passed in the app with no CSP violations. A clean app run of C alone has not been done.

**Choice rule:** C if it is a stable release and passes all five; else B if it passes; else A. The chosen file goes to `crates/diskmap-core/assets/htmx.min.js`, with a `VERSION` file (tag, URL, sha256). A test checks the built-in bytes against that hash.

Downloads go in a fresh, empty `scratch/vendor/<option>/` folder and stay untrusted until hashed. Results go in `scratch/spike-1a.md`.

**Needs from the researcher:** allow `github.com` and `objects.githubusercontent.com` for fetch, or place the release files in `scratch/vendor/`.

### 1b. TCC and signing

A signed bundle walks `~/Library`, including `Containers` and `Group Containers`. Record which prompts appear, and whether Full Disk Access survives a rebuild with (i) an ad hoc signature and (ii) a stable identity.

### 1c. Crates

`cargo fetch` works once `crates.io` and `static.crates.io` are allowed.

## 11. Verification

| Area | Test | Pass when |
|---|---|---|
| Walk | Known-answer trees in a temp folder: sparse files, hard links (same and different folders), symlinks, `CACHEDIR.TAG`, `target/debug`, `node_modules`, a non-UTF-8 name, an unreadable folder (mode 000), a mounted disk image | Sizes equal the `st_blocks x 512` sums; errors and mounts listed |
| Walk | The same trees, and a few real folders, against `/usr/bin/du -k` and `du -kx` | Equal (real folders: within live-disk drift) |
| Rules | A unit test per rule; disjointness | Each case classified as expected; no candidate inside another |
| Snapshot | Measure, save, load, then act on a non-UTF-8 name | The recorder sees the exact original bytes |
| Layout | Property tests on random trees | Areas proportional to size within 1e-9; no overlaps; children sum to parent; no zero-area tile |
| Model | Every zoomable node has a view; every link and action id resolves; stale `snap` | All resolve; stale gives 409 |
| Render | Hostile names: `<script>`, quotes, `"><svg onload=...>`, newlines | Escaped; no new elements or attributes |
| Handler | Every route | CSP and other headers present; unknown id or asset gives 404 |
| Actions | Recorder for `open`: `..`, missing path, file to terminal, relative path, NUL, unknown action | Refused, or the parent folder used for a file |
| IPC | Oversized message, unknown field, unknown action, message from a non-`du://` page | Dropped |
| Web | Wrong key, Host or Origin; missing cookie; missing `X-DU`; the key exchange | Refused; cookie set and redirect |
| htmx | Built-in bytes against the `VERSION` sha256 | Equal |
| App, by hand | Double-click opens it; Refresh shows progress; Cancel stops; Terminal, Finder and Copy work; the access panel appears when access is missing | Checked, with screenshots |
| Timing | Wall time, CPU time, peak memory on `~`, against one run of the archived Python | Recorded per the tool-benchmark skill |

## 12. Plan for @work (each phase ends in a commit)

0. **Housekeeping.** Move the `.py` and `.sh` files to `archive/python/`. Delete `requirements.in`. Add `disk_tree.json`, `disk_usage_*.html`, `/target` and `scratch/` to `.gitignore`. Commit. Generated files stay local and untracked.
1. **Spikes** 1a, 1b, 1c (section 10).
2. **`walk`, `rules`, `snapshot`** with their tests, and the timing baseline.
3. **`layout`, `model`** with property tests.
4. **`render`, `handler`** with escaping, header and route tests.
5. **The app, then `xtask bundle`**, with the hand checks.
6. **`serve`** with its tests.

## 13. Open questions

1. **App name and bundle id.** Decided: "Disk Map", `com.cschin.diskmap`. Licence: MIT, "Copyright (c) 2026 cschin" (`LICENSE`).
2. **`notes.json`** (your remarks on places): keep it as a file in Application Support, or drop it?
3. **Colour categories**, today hard-coded to `Sandbox`, `.ollama`, `Library` and others: derive them from top-level folders and the candidate rules, or a small config file?
4. **Signing identity** for TCC: self-signed certificate or Apple Development?
5. **Snapshot retention:** keep the last 10?
6. **@security review** of sections 7-9 before phase 4.
