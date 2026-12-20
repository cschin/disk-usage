#!/bin/bash
# Show the newest disk-usage page (or the one named) with its menus able to open a terminal or Finder at a place.
# Nothing is measured again. Ctrl-C stops it. Options: see serve.py (--terminal APP, --no-browser).
# Python: $PYTHON if set, else python3 on PATH (standard library only).
D="$(cd "$(dirname "$0")" && pwd)"
exec "${PYTHON:-python3}" "$D/serve.py" "$@"
