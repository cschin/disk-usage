# Disk Map

Where the space on this Mac goes: a native macOS app, written in Rust, that measures your home folder and shows it as
a treemap you can zoom into. It points out likely cleanup candidates (build output, caches, downloaded models, VM disk
images) but **never deletes or changes anything**.

Status: early prototype (0.1.1), macOS only. See [`docs/usage.md`](docs/usage.md) for how to use it and
[`docs/design.md`](docs/design.md) for the design.

## What it does

- **Measures** the home folder the way `du -x` does: allocated blocks, hard links counted once, symlinks not followed,
  one device only. iCloud / File Provider folders (`~/Library/CloudStorage`, `~/Library/Mobile Documents`) are skipped,
  so nothing gets downloaded. Folders it cannot read are listed, not silently dropped.
- **Shows** a treemap of everything of 1 GiB or more, at any depth. Single-subfolder chains collapse into one tile.
  Every view is laid out in Rust ahead of time; the page only swaps in ready-made HTML.
- **Finds cleanup candidates** by general rules (Cargo `target/`, `CACHEDIR.TAG`, `node_modules` and similar caches,
  `~/.cache`, `~/Library/Caches`, model stores, `~/Downloads`, partial downloads, VM images). A rule says what
  something usually is, not that you no longer need it.
- **Helps you act yourself:** right-click a tile to open Terminal there, show it in Finder, copy its path, or measure that folder
  again in more detail ("Measure deeper here").

## Build and run

Needs macOS (Apple Silicon tested) and a Rust toolchain.

```sh
cargo test --workspace          # unit and known-answer tests
cargo xtask bundle              # builds target/bundle/Disk Map.app (signed ad hoc)
open "target/bundle/Disk Map.app"
```

Command line, without the window:

```sh
cargo run --release -p diskmap -- measure --min-size 500M
cargo run --release -p diskmap -- serve     # the map in your browser, this Mac only
cargo run --release -p diskmap -- --help
```

## Privacy and security

- Everything stays on this Mac. The app makes no network connections. `diskmap serve` listens on 127.0.0.1
  only (there is no option to change that), checks Host and Origin, and needs the one-time key from the link it prints.
- Snapshots (which list your folder names and sizes) are saved in
  `~/Library/Application Support/Disk Map/snapshots/`, never in this repository.
- The page runs under a strict Content Security Policy (no inline script or style, no eval). It never sends a path:
  actions carry a node id that Rust looks up and checks, and programs are started with `/usr/bin/open` without a shell.
- To see `~/Library` fully, grant the app Full Disk Access in System Settings › Privacy & Security. With an ad hoc
  signature macOS may forget that grant after each rebuild; sign with a stable identity (`--sign` / `DISKMAP_SIGN_ID`).

## Layout

| Path | What |
|---|---|
| `crates/diskmap-core` | Measuring, candidate rules, treemap layout, snapshot format, page rendering (maud), request handler, action checks |
| `crates/diskmap` | The app (wry + tao), the command line (lexopt) and the local web server (axum) |
| `xtask` | `cargo xtask bundle`: `Info.plist`, icon drawn in Rust, code signature |
| `docs/` | Usage guide; design document (a working draft: it also plans parts not built yet) |
| `tools/grant-access.sh` | Fetches crates and vendor files for an offline development sandbox |
| `tools/release.sh` | Builds a signed `.dmg`, notarizes it and creates the GitHub release (run it in your own terminal) |
| `archive/python` | The retired Python version, kept for reference; nothing depends on it |

## Releasing

Needs a Developer ID Application certificate, a `notarytool` keychain profile and `gh auth login`; the one-time
setup is at the top of `tools/release.sh`. Bump `version` in `Cargo.toml`, commit and push, then:

```sh
export DISKMAP_SIGN_ID="Developer ID Application: Your Name (TEAMID)"
tools/release.sh check       # read-only: reports anything missing
tools/release.sh all         # test, bundle, dmg, notarize, staple, tag, draft GitHub release
```

The same with flags, reusing a Developer ID and notary profile already set up for another app (the `STRATA_`
names are read when the `DISKMAP_` ones are unset):

```sh
STRATA_SIGN_ID="Developer ID Application: Your Name (TEAMID)" \
STRATA_NOTARY_PROFILE=strata-notary \
bash tools/release.sh --dmg --notarize            # add --github for the draft GitHub release
```

`tools/release.sh dmg --adhoc` makes a trial image, signed ad hoc, without an Apple account. It is for this Mac
only: Gatekeeper blocks it elsewhere.

## Not yet done

A full native menu bar (the app menu has only About, Hide, ⌘H, and Quit, ⌘Q), cleanup-script suggestions, and a universal
(Intel + Apple Silicon) build.

## Licence

MIT, see `LICENSE`.
