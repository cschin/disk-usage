# Using Disk Map

## Install

```sh
cargo xtask bundle                         # or: cargo xtask bundle --sign "Your Identity"
cp -R "target/bundle/Disk Map.app" ~/Applications/
```

Open it from Finder or the Dock. Keeping it in one place (`~/Applications`) lets a Full Disk Access grant stick to it.

Signing: `--sign IDENTITY` or the `DISKMAP_SIGN_ID` environment variable picks a code-signing identity from your
keychain. Without one the bundle is signed ad hoc, and macOS may ask for folder access again after each rebuild.

## The app

1. **Measure again** walks your home folder (plus `/Applications` and `/opt/homebrew` for the totals). A progress bar shows
   how far it is; **Cancel** stops it. The result is saved as a snapshot; the 10 newest are kept.
2. **The map:** each tile is a folder or file of 1 GiB or more; smaller items are grouped as "(smaller items)".
   - Click a tile to zoom in. The bar above the map shows where you are: **↑ Up** (or **Esc**) goes up one level,
     a path segment jumps to that folder, and **Actions ▾** opens the right-click menu for the folder on screen.
   - **⌘Q** quits the app and **⌘H** hides it (the Disk Map menu). Closing the window also quits.
   - **Disk Map › About Disk Map** shows the version, the git revision (the number of commits) and the commit
     hash. The window title shows the same, e.g. `Disk Map 0.1.0 · r17 · 51c13cde14c7`. A hash ending in
     `+changes` means the build had uncommitted changes.
   - A tile labelled `a/b/c` is a chain of folders that each hold a single large subfolder.
3. **Right-click a tile:**
   - *Open Terminal here*: opens Terminal at that folder (at the enclosing folder for a file).
   - *Show in Finder*.
   - *Copy path* / *Copy cd command*: puts the path, or a quoted `cd` command, on the clipboard.
   - *Measure deeper here* (app only, folders in your home folder): measures that folder again, keeping items down to 10 MiB, and saves a new snapshot.
4. **Candidates table:** places that match a cleanup rule, each 100 MiB or more. Nothing inside a candidate is listed
   twice, so the total is what removing them all would free.
5. **Snapshots folder** button: shows `~/Library/Application Support/Disk Map/snapshots/` in Finder.

**Times:** the page shows times ("Measured …", "measured deeper …") in the time zone set in System Settings ›
General › Date & Time, as `YYYY-MM-DD HH:MM ZONE`. Daylight saving follows the date shown. Snapshots store Unix
seconds, so they read correctly after a zone change; the log file stays in UTC.

**Log:** the app writes problems to `~/Library/Logs/Disk Map/diskmap.log` (and to stderr): page script errors,
CSP violations, refused IPC messages, and programs that could not be started. The file is readable by you only
(0600). At 1 MiB it is renamed to `diskmap.log.1` and a new one is started. Open it with Console.app or `tail -f`.

Folders the app could not read are listed. If many are under `~/Library`, give Disk Map Full Disk Access in
System Settings › Privacy & Security, then measure again.

## The command line

The binary inside the bundle (`Disk Map.app/Contents/MacOS/diskmap`), or `cargo run --release -p diskmap --`:

```
Disk Map: where the space on this Mac goes. It never deletes anything.

Usage:
  diskmap                       open the app
  diskmap measure [OPTIONS]     measure the home folder and save a snapshot
  diskmap serve [--snapshot FILE]
                                show the map in your browser, served on
                                127.0.0.1 only (this Mac); prints a link with
                                a one-time key. There is no option to serve
                                other machines.
  diskmap --help                show this help
  diskmap --version             show the version, git revision and commit

Options for measure:
  --out FILE        where to write the snapshot
                    (default: ~/Library/Application Support/Disk Map/snapshots/)
  --depth N         keep at most N levels below the home folder (default: no limit)
  --min-size SIZE   smallest item kept in the map, e.g. 1G, 500M (default: 1G);
                    smaller items are shown together as "(smaller items)"

Options for serve:
  --snapshot FILE   the snapshot to show (default: the newest saved one)
```

Example: `diskmap measure --min-size 500M --out /tmp/home.json`.

Snapshots are JSON (`schema_version` 2). They contain your folder names and sizes: treat them as private.

## What it will not do

Delete, move or change your files. It only writes its own snapshots.

## In your browser (`diskmap serve`)

```sh
diskmap serve                         # the newest saved snapshot
diskmap serve --snapshot home.json    # a given one
```

It prints a link such as `http://127.0.0.1:50188/?k=…`. Open it in your browser on this Mac; Ctrl-C stops the server.

- It listens on 127.0.0.1 only, on a random port. No option can make it serve other machines.
- The link works once: on first visit its key is swapped for a session cookie. Opening it again, or any request without the cookie, is refused (403). Restart `diskmap serve` for a new link.
- Right-click actions work as in the app (Terminal, Finder, copy). Measuring is only in the app.
