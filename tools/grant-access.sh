#!/bin/bash
# Things the agent's sandbox cannot do for the Disk Map port (docs/design.md): run this yourself, in your own terminal.
# It changes nothing outside this project except cargo's download cache (~/.cargo/registry), and only when asked to.
# Nothing it downloads is run: files are saved, hashed and recorded for review.
#
#   tools/grant-access.sh check     read-only: toolchain, signing identities, network reach (default)
#   tools/grant-access.sh crates    fill cargo's cache with the crates the plan uses, so the sandbox builds --offline
#   tools/grant-access.sh htmx      download the htmx releases spike 1a compares into scratch/vendor/, with sha256
#   tools/grant-access.sh signing   list code-signing identities and say how to make a stable one (changes nothing)
#   tools/grant-access.sh all       check, crates, htmx, signing
#
# Hosts it contacts: index.crates.io, static.crates.io (crates); api.github.com, github.com, codeload.github.com (htmx).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VENDOR="$ROOT/scratch/vendor"
PREFETCH="$ROOT/scratch/prefetch-crates"
REPO="bigskysoftware/htmx"
TAG_RE='^v?[0-9]+\.[0-9]+\.[0-9]+([-.+][A-Za-z0-9.]+)?$'

say()  { printf '%s\n' "$*"; }
ok()   { printf '  ok    %s\n' "$*"; }
bad()  { printf '  MISS  %s\n' "$*"; }

check() {
    say "== toolchain"
    for t in cargo rustc iconutil codesign security shasum curl tar plutil; do
        if command -v "$t" >/dev/null 2>&1; then ok "$t: $(command -v "$t")"; else bad "$t not found"; fi
    done
    command -v cargo >/dev/null 2>&1 && ok "$(cargo --version)"
    if xcode-select -p >/dev/null 2>&1; then ok "developer tools: $(xcode-select -p)"; else bad "developer tools: run xcode-select --install"; fi
    ok "macOS $(sw_vers -productVersion 2>/dev/null || echo '?'), $(uname -m)"

    say "== network (HEAD requests, 10 s each)"
    for u in https://index.crates.io/config.json https://static.crates.io/ https://api.github.com/ https://github.com/ https://codeload.github.com/; do
        if curl -sS -o /dev/null -I --max-time 10 "$u" 2>/dev/null; then ok "$u"; else bad "$u unreachable"; fi
    done

    say "== code-signing identities"
    security find-identity -v -p codesigning 2>/dev/null | sed 's/^/  /' || bad "security find-identity failed"
}

crates() {
    say "== prefetching crates into ~/.cargo/registry (latest versions; a throwaway manifest in scratch/)"
    command -v cargo >/dev/null || { bad "cargo not found"; return 1; }
    rm -rf "$PREFETCH"
    mkdir -p "$PREFETCH/src"
    : > "$PREFETCH/src/lib.rs"
    cat > "$PREFETCH/Cargo.toml" <<'EOF'
[package]
name = "prefetch-crates"
version = "0.0.0"
edition = "2021"
publish = false

[workspace]

[dependencies]
serde = { version = "*", features = ["derive"] }
serde_json = "*"
maud = "*"
libc = "*"
lexopt = "*"
wry = "*"
tao = "*"
axum = "*"
tokio = { version = "*", features = ["rt-multi-thread", "macros", "net", "sync", "time"] }
png = "*"
EOF
    (cd "$PREFETCH" && cargo fetch)
    ok "fetched; resolved versions are in $PREFETCH/Cargo.lock"
    grep -A1 -E '^name = "(wry|tao|axum|tokio|maud|serde|png|lexopt)"$' "$PREFETCH/Cargo.lock" | grep -v '^--' | paste - - | sed 's/^/  /'
}

# Download one tag's source archive into its own new folder; record what it holds. Nothing in it is run.
fetch_tag() {
    local label="$1" tag="$2" pre="$3" dir src tgz min
    [[ "$tag" =~ $TAG_RE ]] || { bad "refusing odd tag name: $tag"; return 1; }
    dir="$VENDOR/$label-$tag"
    [[ -e "$dir" ]] && { ok "$label $tag already downloaded: $dir"; return 0; }
    mkdir -p "$dir/src"
    tgz="$dir/$tag.tar.gz"
    curl -fsSL --max-time 120 -o "$tgz" "https://github.com/$REPO/archive/refs/tags/$tag.tar.gz"
    tar -xzf "$tgz" -C "$dir/src" --no-same-owner --no-same-permissions
    min="$(find "$dir/src" -path '*/dist/htmx.min.js' -type f | head -n 1)"
    {
        printf '\n## %s: %s\n\n' "$label" "$tag"
        printf -- '- release: https://github.com/%s/releases/tag/%s (prerelease: %s)\n' "$REPO" "$tag" "$pre"
        printf -- '- archive: https://github.com/%s/archive/refs/tags/%s.tar.gz\n' "$REPO" "$tag"
        printf -- '- archive sha256: %s\n' "$(shasum -a 256 "$tgz" | cut -d' ' -f1)"
        if [[ -n "$min" ]]; then
            printf -- '- file: %s\n' "${min#"$ROOT/"}"
            printf -- '- file sha256: %s\n' "$(shasum -a 256 "$min" | cut -d' ' -f1)"
            printf -- '- file bytes: %s\n' "$(wc -c < "$min" | tr -d ' ')"
        else
            printf -- '- no dist/htmx.min.js in this tag; dist files present:\n'
            find "$dir/src" -path '*/dist/*.js' -type f | sed "s|^$ROOT/|    - |" | head -n 20
        fi
        printf -- '- licence files: %s\n' "$(find "$dir/src" -maxdepth 2 -iname 'LICEN[CS]E*' -type f | sed "s|^$ROOT/||" | tr '\n' ' ')"
    } >> "$VENDOR/RECORD.md"
    ok "$label $tag -> ${dir#"$ROOT/"}"
}

htmx() {
    say "== htmx releases for spike 1a"
    mkdir -p "$VENDOR"
    local list i tag pre draft latest="" latest_pre="" stable2=""
    list="$(mktemp -d)/releases.json"
    curl -fsSL --max-time 30 -H 'Accept: application/vnd.github+json' -o "$list" \
        "https://api.github.com/repos/$REPO/releases?per_page=60"
    {
        printf '# htmx downloads for spike 1a, %s\n\nReleases seen (newest first, as GitHub lists them):\n\n' "$(date '+%Y-%m-%d %H:%M')"
    } > "$VENDOR/RECORD.md"
    for ((i = 0; i < 60; i++)); do
        tag="$(plutil -extract "$i.tag_name" raw -o - "$list" 2>/dev/null)" || break
        pre="$(plutil -extract "$i.prerelease" raw -o - "$list" 2>/dev/null || echo '?')"
        draft="$(plutil -extract "$i.draft" raw -o - "$list" 2>/dev/null || echo '?')"
        printf -- '- %s (prerelease: %s)\n' "$tag" "$pre" >> "$VENDOR/RECORD.md"
        [[ "$draft" == "true" ]] && continue
        [[ -z "$latest" ]] && { latest="$tag"; latest_pre="$pre"; }
        [[ -z "$stable2" && "$pre" == "false" && "$tag" =~ ^v?2\. ]] && stable2="$tag"
    done
    [[ -n "$stable2" ]] && fetch_tag B-htmx2 "$stable2" false || bad "no stable 2.x release found"
    if [[ -n "$latest" && "$latest" != "$stable2" ]]; then
        fetch_tag C-latest "$latest" "$latest_pre"
    else
        ok "latest release is the same as B ($latest)"
        printf '\n## C-latest: same as B (%s)\n' "$latest" >> "$VENDOR/RECORD.md"
    fi
    say "  record: ${VENDOR#"$ROOT/"}/RECORD.md"
}

signing() {
    say "== signing (nothing is changed)"
    security find-identity -v -p codesigning 2>/dev/null | sed 's/^/  /' || true
    cat <<'EOF'
  For Full Disk Access to survive rebuilds, the app needs a stable signing identity. Either:
  - an "Apple Development" identity from Xcode (Settings > Accounts), if one is listed above; or
  - a self-signed one: Keychain Access > Certificate Assistant > Create a Certificate...
      Name: Disk Map Dev   Identity Type: Self-Signed Root   Certificate Type: Code Signing
  Then tell the agent the identity's name. Full Disk Access is granted later, once the app is built:
  System Settings > Privacy & Security > Full Disk Access > + > Disk Map.app
EOF
}

case "${1:-check}" in
    check)   check ;;
    crates)  crates ;;
    htmx)    htmx ;;
    signing) signing ;;
    all)     check; crates; htmx; signing ;;
    -h|--help|help) sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//' ;;
    *) say "unknown step: $1 (try --help)"; exit 2 ;;
esac
