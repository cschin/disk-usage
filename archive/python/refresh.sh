#!/bin/bash
# Measure the home folder again (a few minutes), write a new dated treemap page beside this script, and show it
# with view.sh's viewer, so the page's menus can open a terminal at a place. Ctrl-C stops the viewer.
# Python: $PYTHON if set, else python3 on PATH (standard library only).
D="$(cd "$(dirname "$0")" && pwd)"
PY="${PYTHON:-python3}"
OUT="$D/disk_usage_$(date +%F).html"
"$PY" "$D/measure_tree.py" "$D/disk_tree.json" && "$PY" "$D/make_treemap.py" "$D/disk_tree.json" "$OUT" && exec "$PY" "$D/serve.py" "$OUT"
