# Retired Python version

The original disk-usage explorer, kept for reference only.
No Rust code, test or build step reads from this folder.
The Rust replacement is described in `docs/design.md`.

- `measure_tree.py`: walks `~`, writes the old `disk_tree.json` format.
- `make_treemap.py`: builds the self-contained HTML treemap.
- `serve.py`: serves it on 127.0.0.1 with open-terminal / reveal actions.
- `refresh.sh`, `view.sh`: wrappers; they use the folder they live in and `$PYTHON` (default `python3`).
