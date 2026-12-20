"""Show a disk-usage page so that its menus can open a terminal, or Finder, at a place. A page opened as a file cannot
start a program. This serves the page to this machine only (127.0.0.1, a port of its own, a key made for this run that
is in the address it opens and in the page it serves) and does two things when the page asks with that key: open the
terminal app at a folder, show an item in Finder. It runs nothing else and changes no file. Ctrl-C stops it.

    python serve.py [PAGE.html] [--terminal APP] [--no-browser]

PAGE: the newest disk_usage_*.html beside this script when not given; it is read again on every load, so a page made
again shows after a reload. APP: a name ("Terminal", "iTerm", "cmux") or a bundle id; when not given, the terminal app
this was started from if it is one checked to open at a folder, else Terminal (DISK_USAGE_TERMINAL sets it too).
"""
import argparse, glob, hmac, json, os, re, secrets, subprocess, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

HERE = os.path.dirname(os.path.abspath(__file__))
OPEN = os.environ.get("DISK_USAGE_OPEN", "/usr/bin/open")      # the tests put a recorder here
# Each lists folders among what it opens (its Info.plist), so "open -b ID FOLDER" gives a shell in that folder.
FOLDER_TERMINALS = ("com.apple.Terminal", "com.googlecode.iterm2", "com.cmuxterm.app")
MAX_BODY = 1 << 16


def terminal_args(app):
    """The `open` arguments that name the terminal app: -b for a bundle id, -a for a name or a path."""
    if not app:
        started_from = os.environ.get("__CFBundleIdentifier", "")
        app = started_from if started_from in FOLDER_TERMINALS else "com.apple.Terminal"
    # A bundle id may itself end in ".app" (com.cmuxterm.app): the ones known are taken as ids before the name rule.
    if app in FOLDER_TERMINALS or (re.fullmatch(r"[A-Za-z0-9-]+(\.[A-Za-z0-9-]+){2,}", app) and not app.endswith(".app")):
        return ["-b", app]
    return ["-a", app]


def run_open(args):
    """Run `open`; None when it worked, else what it said."""
    try:
        r = subprocess.run([OPEN] + args, capture_output=True, text=True, timeout=20)
    except (OSError, subprocess.TimeoutExpired) as e:
        return str(e)
    if r.returncode:
        return (r.stderr.strip().splitlines() or [f"open ended with {r.returncode}"])[0]
    return None


def do(what, path, term):
    """One action of the page. Returns (ok, message)."""
    if not isinstance(path, str) or not path.startswith("/") or "\0" in path:
        return False, "Not a full path"
    path = os.path.normpath(path)
    if not os.path.exists(path):
        return False, f"No longer there: {path}"
    if what == "terminal":
        # Only ever a folder: a terminal app handed a file may run it.
        folder = path if os.path.isdir(path) else os.path.dirname(path)
        err = run_open(term + [folder])
        return (False, f"The terminal did not open: {err}") if err else (True, f"Terminal opened at {folder}")
    if what == "finder":
        err = run_open(["-R", path])
        return (False, f"Finder did not open: {err}") if err else (True, "Shown in Finder")
    return False, "Unknown action"


def handler(page_path, key, term):
    class H(BaseHTTPRequestHandler):
        server_version = "disk-usage"

        def log_message(self, *a):
            pass

        def here(self):
            """True when the request names this server as it was started: not another name pointed at 127.0.0.1."""
            port = self.server.server_address[1]
            return self.headers.get("Host", "") in (f"127.0.0.1:{port}", f"localhost:{port}")

        def send(self, code, body, kind):
            body = body.encode()
            self.send_response(code)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(body)

        def reply(self, code, ok, msg):
            self.send(code, json.dumps({"ok": ok, ("said" if ok else "error"): msg}), "application/json")

        def do_GET(self):
            u = urlsplit(self.path)
            given = (parse_qs(u.query).get("k") or [""])[0]
            if not self.here() or u.path != "/" or not hmac.compare_digest(given, key):
                return self.send(404, "Not here. Open the address that serve.py printed.\n", "text/plain; charset=utf-8")
            try:
                page = open(page_path, encoding="utf-8").read()
            except OSError as e:
                return self.send(500, f"The page cannot be read: {e}\n", "text/plain; charset=utf-8")
            page = page.replace("</head>", f'<script>window.DU_TOKEN="{key}";</script></head>', 1)
            self.send(200, page, "text/html; charset=utf-8")

        def do_POST(self):
            port = self.server.server_address[1]
            origin = self.headers.get("Origin")
            if (not self.here() or self.path != "/act"
                    or origin not in (None, f"http://127.0.0.1:{port}", f"http://localhost:{port}")
                    or not hmac.compare_digest(self.headers.get("X-DU-Token", ""), key)):
                return self.reply(403, False, "Not allowed")
            try:
                size = int(self.headers.get("Content-Length", ""))
                if not 0 < size <= MAX_BODY:
                    raise ValueError
                req = json.loads(self.rfile.read(size))
                what, path = req["what"], req["path"]
            except (ValueError, KeyError, TypeError):
                return self.reply(400, False, "Not understood")
            ok, msg = do(what, path, term)
            print(("  " if ok else "  refused: ") + msg, flush=True)
            self.reply(200, ok, msg)

    return H


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("page", nargs="?", help="the page to show (default: the newest disk_usage_*.html beside this script)")
    ap.add_argument("--terminal", default=os.environ.get("DISK_USAGE_TERMINAL"), help="terminal app: a name or a bundle id")
    ap.add_argument("--no-browser", action="store_true", help="print the address and do not open it")
    a = ap.parse_args()
    page = a.page
    if not page:
        pages = sorted(glob.glob(os.path.join(HERE, "disk_usage_*.html")))
        if not pages:
            sys.exit(f"no disk_usage_*.html in {HERE}: run refresh.sh first")
        page = pages[-1]
    if not os.path.isfile(page):
        sys.exit(f"no such page: {page}")
    term = terminal_args(a.terminal)
    key = secrets.token_urlsafe(24)
    srv = ThreadingHTTPServer(("127.0.0.1", 0), handler(os.path.abspath(page), key, term))
    url = f"http://127.0.0.1:{srv.server_address[1]}/?k={key}"
    print(f"page      {os.path.abspath(page)}\nterminal  open {' '.join(term)} FOLDER\naddress   {url}\nCtrl-C stops it.", flush=True)
    if not a.no_browser:
        err = run_open([url])
        if err:
            print(f"the browser did not open ({err}): open the address yourself", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        print("\nstopped")
    finally:
        srv.server_close()


if __name__ == "__main__":
    main()
