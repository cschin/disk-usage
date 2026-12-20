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
   - Click a tile to zoom in. **Esc** or the breadcrumb goes back up.
   - A tile labelled `a/b/c` is a chain of folders that each hold a single large subfolder.
3. **Right-click a tile:**
   - *Open Terminal here*: opens Terminal at that folder (at the enclosing folder for a file).
   - *Show in Finder*.
   - *Copy path* / *Copy cd command*: puts the path, or a quoted `cd` command, on the clipboard.
   - *Measure deeper here* (app only, folders in your home folder): measures that folder again, keeping items down to 10 MiB, and saves a new snapshot.
4. **Candidates table:** places that match a cleanup rule, each 100 MiB or more. Nothing inside a candidate is listed
   twice, so the total is what removing them all would free.
5. **Snapshots folder** button: shows `~/Library/Application Support/Disk Map/snapshots/` in Finder.

Folders the app could not read are listed. If many are under `~/Library`, give Disk Map Full Disk Access in
System Settings › Privacy & Security, then measure again.

## The command line

The binary inside the bundle (`Disk Map.app/Contents/MacOS/diskmap`), or `cargo run --release -p diskmap --`:

```
diskmap                       open the app
diskmap measure [OPTIONS]     measure the home folder and save a snapshot
diskmap --help                show this help
diskmap --version             show the version

Options for measure:
  --out FILE        where to write the snapshot
                    (default: ~/Library/Application Support/Disk Map/snapshots/)
  --depth N         keep at most N levels below the home folder (default: no limit)
  --min-size SIZE   smallest item kept in the map, e.g. 1G, 500M (default: 1G);
                    smaller items are shown together as "(smaller items)"
```

Example: `diskmap measure --min-size 500M --out /tmp/home.json`.

Snapshots are JSON (`schema_version` 2). They contain your folder names and sizes: treat them as private.

## What it will not do

Delete, move or change your files. It only writes its own snapshots.
