"""Measure the home folder for the disk-usage treemap: the allocated size of every file (as du counts it: blocks,
links not followed, each hard-linked inode once), kept as a tree down to MAXD levels for entries of at least MIN
bytes, the rest folded into one node per folder. Along the way it marks what can usually be removed or made again,
by generic rules (no list of paths): build output, caches, downloads and downloaded models, unfinished downloads and
git packs, virtual-machine disk images. Each node carries how many of its bytes are such candidates and when anything
in it last changed; every candidate of at least CAND_MIN bytes, at any depth, is listed.

    python measure_tree.py OUT.json
"""
import json, os, re, stat, subprocess, sys

HOME = os.path.expanduser("~")
MIN = 1 << 30          # nodes kept in the tree: 1 GiB and over
MAXD = 4               # levels below the home folder
CAND_MIN = 100 << 20   # candidates listed: 100 MiB and over

CACHE_NAMES = {"__pycache__", ".pytest_cache", ".mypy_cache", ".ruff_cache", "node_modules", ".gradle", ".next",
               ".parcel-cache", ".tox", ".nox"}
CACHE_PARENTS = {os.path.join(HOME, ".cache"), os.path.join(HOME, "Library/Caches")}
MODEL_DIRS = {os.path.join(HOME, ".ollama"), os.path.join(HOME, ".cache/huggingface"), os.path.join(HOME, ".lmstudio"),
              os.path.join(HOME, ".cache/lm-studio")}
DOWNLOADS = os.path.join(HOME, "Downloads")
VM_SUFFIXES = (".img", ".qcow2", ".vmdk", ".vdi", ".sparseimage")   # .raw only as Docker.raw: other .raw files are data
PARTIAL = re.compile(r"(\.part(\.\d+)?|\.crdownload|\.download|\.partial)$")


def classify_dir(path, name, names):
    """Why a folder can usually be removed or made again; None when nothing says so."""
    if path in MODEL_DIRS:
        return "downloaded models"
    if name == "target" and ({"debug", "release"} & names):
        return "build output (cargo clean)"
    if "CACHEDIR.TAG" in names:
        return "build output or cache (CACHEDIR.TAG)"
    if name in CACHE_NAMES:
        return "cache"
    parent = os.path.dirname(path)
    if parent in CACHE_PARENTS:
        return "cache"
    if parent == DOWNLOADS:
        return "download"
    return None


def classify_file(path, name, size):
    """Why a file can usually be removed; None when nothing says so."""
    if name.startswith("tmp_pack_") and "/.git/objects/pack" in path:
        return "unfinished git pack"
    if PARTIAL.search(name):
        return "unfinished download"
    if size >= (1 << 30) and (name.endswith(VM_SUFFIXES) or name == "Docker.raw"):
        return "virtual-machine disk image"
    if os.path.dirname(path) == DOWNLOADS:
        return "download"
    return None


seen = set()
candidates = []


def walk(path, depth, inherited):
    """(total bytes, candidate bytes, newest mtime, node) for a folder; `inherited`: inside a candidate already."""
    total = cand = 0
    newest = 0.0
    kids = []
    try:
        entries = list(os.scandir(path))
    except OSError:
        return 0, 0, 0.0, None
    name = os.path.basename(path)
    kind = None if inherited else classify_dir(path, name, {e.name for e in entries})
    inside = inherited or kind is not None
    for e in entries:
        try:
            st = e.stat(follow_symlinks=False)
        except OSError:
            continue
        if stat.S_ISDIR(st.st_mode):
            size, c, m, node = walk(e.path, depth + 1, inside)
            total += size; cand += c; newest = max(newest, m)
            if depth < MAXD and size >= MIN:
                kids.append(node if node else {"name": e.name, "size": size})
        else:
            if st.st_nlink > 1:
                key = (st.st_dev, st.st_ino)
                if key in seen:
                    continue
                seen.add(key)
            b = st.st_blocks * 512
            total += b
            newest = max(newest, st.st_mtime)
            fkind = None if inside else classify_file(e.path, e.name, b)
            if inside or fkind:
                cand += b
            if fkind and b >= CAND_MIN:
                candidates.append({"path": e.path, "size": b, "kind": fkind, "mtime": st.st_mtime})
            if depth < MAXD and b >= MIN:
                f = {"name": e.name, "size": b, "mtime": st.st_mtime, "cand": b if (inside or fkind) else 0}
                if fkind:
                    f["kind"] = fkind
                kids.append(f)
    if kind:
        cand = total
        if total >= CAND_MIN:
            candidates.append({"path": path, "size": total, "kind": kind, "mtime": newest})
    node = {"name": name or path, "size": total, "cand": cand, "mtime": newest}
    if kind:
        node["kind"] = kind
    if kids:
        kids.sort(key=lambda k: -k["size"])
        rest = total - sum(k["size"] for k in kids)
        if rest >= (256 << 20):
            kids.append({"name": "(smaller items)", "size": rest})
        node["children"] = kids
    return total, cand, newest, node


def du(p):
    try:
        return int(subprocess.run(["du", "-sk", p], capture_output=True, text=True).stdout.split()[0]) * 1024
    except Exception:
        return 0


if __name__ == "__main__":
    _, _, _, home = walk(HOME, 0, False)
    home["name"] = "~ (home)"
    vfs = os.statvfs(HOME)
    candidates.sort(key=lambda c: -c["size"])
    out = {"home_dir": HOME, "total": vfs.f_blocks * vfs.f_frsize, "free": vfs.f_bavail * vfs.f_frsize, "home": home,
           "applications": du("/Applications"), "homebrew": du("/opt/homebrew"), "candidates": candidates,
           "date": subprocess.run(["date", "+%Y-%m-%d %H:%M"], capture_output=True, text=True).stdout.strip()}
    # written whole, then renamed into place: a reader, or another run, never sees half a file
    tmp = f"{sys.argv[1]}.tmp-{os.getpid()}"
    with open(tmp, "w") as f:
        json.dump(out, f)
    os.replace(tmp, sys.argv[1])
    print("measured", out["date"], f"{len(candidates)} candidates")
