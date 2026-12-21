#!/bin/bash
# Build a signed, notarized Disk Map .dmg and publish it as a GitHub release.
# Run it yourself, in your own terminal: it needs your keychain, Apple's notary service and GitHub.
#
#   tools/release.sh check              read-only: tools, git state, signing identity, notary profile, gh login
#   tools/release.sh dmg [--adhoc]      test, bundle (hardened runtime), make and sign dist/DiskMap-VERSION.dmg
#                                       --adhoc: ad hoc signature, for a local trial only (cannot be notarized)
#   tools/release.sh notarize           submit the .dmg to Apple, wait, staple the ticket, check Gatekeeper accepts it
#   tools/release.sh publish [--publish] [--notes FILE]
#                                       tag vVERSION at HEAD, push the tag, create the GitHub release with the .dmg
#                                       a DRAFT by default; --publish makes it public at once
#   tools/release.sh all [--publish] [--notes FILE]   check, dmg, notarize, publish
#
# Or with flags, as Pangea Strata's build.sh takes them:
#   tools/release.sh --dmg [--notarize] [--github [--publish] [--notes FILE]]
#                                       --dmg: the dmg step; --notarize: then notarize; --github: then publish
#
# Settings (environment); the STRATA_ names are read too, so the identity and notary profile already
# set up for Pangea Strata are reused as they are (the DISKMAP_ name wins when both are set):
#   DISKMAP_SIGN_ID / STRATA_SIGN_ID                 "Developer ID Application: Your Name (TEAMID)" (required)
#   DISKMAP_NOTARY_PROFILE / STRATA_NOTARY_PROFILE   notarytool keychain profile (default: diskmap-notary)
# e.g.
#   STRATA_SIGN_ID="Developer ID Application: NAME (TEAM)" STRATA_NOTARY_PROFILE=strata-notary \
#     bash tools/release.sh --dmg --notarize
#
# One-time setup (needs a paid Apple Developer account):
#   1. Create a "Developer ID Application" certificate (Xcode > Settings > Accounts > Manage Certificates,
#      or developer.apple.com) so it shows in: security find-identity -v -p codesigning
#   2. Store notary credentials in your keychain (an app-specific password from appleid.apple.com):
#        xcrun notarytool store-credentials diskmap-notary --apple-id YOU@EXAMPLE.COM --team-id TEAMID
#   3. gh auth login
#
# The version comes from Cargo.toml ([workspace.package] version); bump it there and commit before releasing.
# Nothing here deletes anything outside dist/. Secrets stay in your keychain; the script never reads or prints them.
set -euo pipefail
# The whole script is read before any of it runs (one group, ended by exit): bash reads a file as it
# goes, so an edit made while a notarization waits would otherwise be read from the wrong place.
{
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
DIST="$ROOT/dist"
APP_NAME="Disk Map"
APP="$ROOT/target/bundle/$APP_NAME.app"
SIGN_ID="${DISKMAP_SIGN_ID:-${STRATA_SIGN_ID:-}}"
PROFILE="${DISKMAP_NOTARY_PROFILE:-${STRATA_NOTARY_PROFILE:-diskmap-notary}}"
MISSES=0

say()  { printf '%s\n' "$*"; }
ok()   { printf '  ok    %s\n' "$*"; }
bad()  { printf '  MISS  %s\n' "$*"; MISSES=$((MISSES + 1)); }
die()  { printf 'release: %s\n' "$*" >&2; exit 1; }

version() {
    # [workspace.package] version = "X.Y.Z"
    awk '/^\[workspace\.package\]/{p=1;next} /^\[/{p=0} p && /^version *=/{gsub(/[" ]/,"",$0); sub(/^version=/,"",$0); print; exit}' Cargo.toml
}
VERSION="$(version)"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][A-Za-z0-9.]+)?$ ]] || die "cannot read a version from Cargo.toml (got '$VERSION')"
TAG="v$VERSION"
DMG="$DIST/DiskMap-$VERSION.dmg"
SUM="$DMG.sha256"

repo_slug() {
    # git@github.com:owner/repo.git or https://github.com/owner/repo(.git)
    git remote get-url origin | sed -E 's#^(git@github\.com:|https://github\.com/)##; s#\.git$##; s#/$##'
}

# ---------------------------------------------------------------- check
git_ready() {
    # Clean tree, on main, HEAD equal to origin/main, tag not yet used. Returns nonzero on any problem.
    local n=0 branch
    branch="$(git rev-parse --abbrev-ref HEAD)"
    if [ "$branch" = main ]; then ok "on branch main"; else bad "on branch '$branch', not main"; n=1; fi
    if [ -z "$(git status --porcelain)" ]; then ok "working tree clean"; else bad "working tree has changes (commit or stash them)"; n=1; fi
    if git fetch --quiet origin main 2>/dev/null; then
        if [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; then ok "HEAD is pushed (origin/main)"
        else bad "HEAD differs from origin/main: git push first"; n=1; fi
    else bad "git fetch origin failed"; n=1; fi
    if git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then bad "tag $TAG already exists locally: bump the version in Cargo.toml"; n=1
    elif [ -n "$(git ls-remote --tags origin "refs/tags/$TAG" 2>/dev/null)" ]; then bad "tag $TAG already exists on origin"; n=1
    else ok "tag $TAG is free"; fi
    return $n
}

check() {
    MISSES=0
    say "== Disk Map $VERSION -> $TAG on $(repo_slug)"
    say "== tools"
    for t in cargo git gh hdiutil codesign shasum ditto plutil spctl lipo; do
        if command -v "$t" >/dev/null 2>&1; then ok "$t"; else bad "$t not found"; fi
    done
    for t in notarytool stapler; do
        if xcrun --find "$t" >/dev/null 2>&1; then ok "xcrun $t"; else bad "xcrun $t not found (xcode-select --install)"; fi
    done
    say "== git"
    git_ready || true
    say "== signing identity"
    if [ -z "$SIGN_ID" ]; then
        bad "DISKMAP_SIGN_ID (or STRATA_SIGN_ID) is not set: \"Developer ID Application: Name (TEAMID)\""
    elif grep -qF "\"$SIGN_ID\"" <<<"$(security find-identity -v -p codesigning)"; then
        case "$SIGN_ID" in
            "Developer ID Application:"*) ok "$SIGN_ID" ;;
            *) bad "'$SIGN_ID' is not a Developer ID Application identity: Apple will not notarize it" ;;
        esac
    else
        bad "identity '$SIGN_ID' not found in: security find-identity -v -p codesigning"
    fi
    say "== notary profile"
    if xcrun notarytool history --keychain-profile "$PROFILE" >/dev/null 2>&1; then ok "keychain profile '$PROFILE' works"
    else bad "keychain profile '$PROFILE' missing or rejected (see setup step 2 at the top of this script)"; fi
    say "== GitHub"
    if gh auth status >/dev/null 2>&1; then ok "gh is logged in"; else bad "gh is not logged in: gh auth login"; fi
    if gh repo view "$(repo_slug)" >/dev/null 2>&1; then ok "repo $(repo_slug) reachable"; else bad "cannot see repo $(repo_slug)"; fi
    if [ "$MISSES" -eq 0 ]; then say "ready"; else say "$MISSES problem(s)"; return 1; fi
}

# ---------------------------------------------------------------- dmg
dmg() {
    local adhoc="$1" id stage info
    if [ "$adhoc" = 1 ]; then id="-"; say "== ad hoc trial build (cannot be notarized)"
    else
        [ -n "$SIGN_ID" ] || die "DISKMAP_SIGN_ID (or STRATA_SIGN_ID) is not set (or use --adhoc for a local trial)"
        id="$SIGN_ID"
        # The identity first, so a missing or untrusted one is said now, not as codesign's error after the build.
        local ids; ids="$(security find-identity -v -p codesigning)"
        case "$ids" in
            *"\"$id\""*) ok "signing identity: $id" ;;
            *) printf '%s\n' "$ids" | sed 's/^/    /' >&2
               die "not a valid signing identity in the keychain: $id (the valid ones are above)" ;;
        esac
        case "$id" in "Developer ID Application:"*) ;; *) die "'$id' is not a Developer ID Application identity: Apple will not notarize it" ;; esac
    fi
    # The build carries the commit hash (window title, About); say when the tree differs from it.
    [ -z "$(git status --porcelain --untracked-files=no)" ] || say "  note  tracked files have changes: this build is marked '+changes'"

    say "== tests"
    cargo test --locked --workspace --quiet
    say "== bundle (hardened runtime)"
    cargo xtask bundle --sign "$id" --hardened
    [ -d "$APP" ] || die "bundle not found: $APP"

    say "== verify the app's signature"
    codesign --verify --deep --strict --verbose=2 "$APP"
    info="$(codesign -dvv "$APP" 2>&1)"
    grep -q 'flags=.*runtime' <<<"$info" || die "hardened runtime flag missing from the signature"
    if [ "$adhoc" = 0 ]; then
        grep -q '^Authority=Developer ID Application' <<<"$info" || die "not signed by a Developer ID Application identity"
        grep -q '^Timestamp=' <<<"$info" || die "signature has no secure timestamp"
    fi
    ok "signature: $(grep -E '^(Identifier|Authority|Signature)=' <<<"$info" | head -2 | tr '\n' ' ')"
    ok "architectures: $(lipo -archs "$APP/Contents/MacOS/diskmap")"

    say "== disk image"
    mkdir -p "$DIST"
    stage="$(mktemp -d "$DIST/stage.XXXXXX")"
    trap 'rm -rf "$stage"' EXIT
    ditto "$APP" "$stage/$APP_NAME.app"
    ln -s /Applications "$stage/Applications"
    rm -f "$DMG" "$SUM"
    # hdiutil create warns it is deprecated on recent macOS, but still works; keep it for macOS 12+.
    hdiutil create -volname "$APP_NAME $VERSION" -srcfolder "$stage" -format UDZO -ov "$DMG"
    rm -rf "$stage"; trap - EXIT
    if [ "$adhoc" = 0 ]; then codesign --force --sign "$id" --timestamp "$DMG"
    else codesign --force --sign - --timestamp=none "$DMG"; fi
    codesign --verify --strict "$DMG"
    hdiutil verify -quiet "$DMG"
    ok "$DMG ($(du -h "$DMG" | cut -f1))"
}

# ---------------------------------------------------------------- notarize
json_field() { plutil -extract "$2" raw -o - "$1" 2>/dev/null || true; }

notarize() {
    local out="$DIST/notary-$VERSION.json" status id mnt rc=0
    [ -f "$DMG" ] || die "no $DMG: run 'tools/release.sh dmg' first"
    # Capture first: under pipefail, `codesign | grep -q` fails when grep exits early and codesign gets SIGPIPE.
    local dinfo; dinfo="$(codesign -dvv "$DMG" 2>&1)" || die "cannot read the signature of $DMG"
    grep -q '^Authority=Developer ID Application' <<<"$dinfo" \
        || die "$DMG is not Developer ID signed (an --adhoc trial cannot be notarized)"
    say "== notarize (this usually takes a few minutes)"
    xcrun notarytool submit "$DMG" --keychain-profile "$PROFILE" --wait --output-format json > "$out" || true
    status="$(json_field "$out" status)"; id="$(json_field "$out" id)"
    say "  submission ${id:-?}: ${status:-no status}"
    if [ "$status" != Accepted ]; then
        if [ -n "$id" ]; then xcrun notarytool log "$id" --keychain-profile "$PROFILE" "$DIST/notary-log-$VERSION.json" || true; fi
        die "notarization not accepted; see $out and $DIST/notary-log-$VERSION.json"
    fi
    say "== staple"
    xcrun stapler staple "$DMG"
    xcrun stapler validate "$DMG"
    say "== Gatekeeper"
    spctl --assess --type open --context context:primary-signature --verbose=2 "$DMG"
    mnt="$(mktemp -d "${TMPDIR:-/tmp}/diskmap-dmg.XXXXXX")"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$mnt" "$DMG"
    spctl --assess --type execute --verbose=2 "$mnt/$APP_NAME.app" || rc=$?
    hdiutil detach -quiet "$mnt" || true
    rmdir "$mnt" 2>/dev/null || true
    [ "$rc" -eq 0 ] || die "Gatekeeper rejected the app inside the image"
    (cd "$DIST" && shasum -a 256 "$(basename "$DMG")" > "$(basename "$SUM")")
    ok "$(cat "$SUM")"
}

# ---------------------------------------------------------------- publish
write_notes() {
    local prev
    prev="$(git describe --tags --abbrev=0 2>/dev/null || true)"
    printf 'Disk Map %s for macOS 12 or later (%s).\n\n' "$VERSION" "$(lipo -archs "$APP/Contents/MacOS/diskmap" 2>/dev/null || echo '?')"
    printf 'Open the .dmg and drag Disk Map to Applications. Signed with a Developer ID and notarized by Apple.\n'
    printf 'To measure all of ~/Library, grant Full Disk Access in System Settings > Privacy & Security.\n\n'
    if [ -n "$prev" ]; then printf '## Changes since %s\n\n' "$prev"; git log --no-merges --format='- %s' "$prev..HEAD"
    else printf '## Changes\n\n'; git log --no-merges --format='- %s' -n 30; fi
    printf '\n## SHA-256\n\n```\n%s\n```\n' "$(cat "$SUM")"
}

publish() {
    local public="$1" notes="$2" slug answer
    local -a draft=(--draft)
    [ "$public" = 1 ] && draft=()
    [ -f "$DMG" ] && [ -f "$SUM" ] || die "no notarized $DMG and .sha256: run dmg and notarize first"
    xcrun stapler validate -q "$DMG" || die "$DMG has no stapled notarization ticket"
    (cd "$DIST" && shasum -a 256 -c "$(basename "$SUM")" >/dev/null) || die "$DMG does not match its .sha256"
    say "== git"
    git_ready || die "git is not ready for a release (see above)"
    slug="$(repo_slug)"
    if [ -z "$notes" ]; then notes="$DIST/notes-$VERSION.md"; write_notes > "$notes"; fi
    [ -f "$notes" ] || die "notes file not found: $notes"

    say "== about to release"
    say "  repo    $slug"
    say "  tag     $TAG at $(git rev-parse --short HEAD) ($(git log -1 --format=%s))"
    say "  assets  $(basename "$DMG"), $(basename "$SUM")"
    say "  notes   $notes"
    if [ "$public" = 1 ]; then say "  state   PUBLIC"; else say "  state   draft"; fi
    printf 'Type the tag (%s) to confirm: ' "$TAG"
    read -r answer
    [ "$answer" = "$TAG" ] || die "not confirmed; nothing was tagged or published"

    git tag -a "$TAG" -m "Disk Map $VERSION"
    git push origin "refs/tags/$TAG"
    gh release create "$TAG" "$DMG" "$SUM" --repo "$slug" --title "Disk Map $VERSION" \
        --notes-file "$notes" --verify-tag ${draft[@]+"${draft[@]}"}
    if [ "$public" = 1 ]; then ok "release $TAG published"
    else ok "release $TAG created as a draft: check it on GitHub, then publish it there"; fi
}

# ---------------------------------------------------------------- main
cmd="${1:-check}"
case "$cmd" in --*) cmd=flags ;; *) [ $# -gt 0 ] && shift ;; esac
ADHOC=0 PUBLIC=0 NOTES="" F_DMG=0 F_NOTARIZE=0 F_GITHUB=0
while [ $# -gt 0 ]; do
    case "$1" in
        --dmg)      F_DMG=1 ;;
        --notarize) F_NOTARIZE=1 ;;
        --github)   F_GITHUB=1 ;;
        -h|--help)  cmd=help ;;
        --adhoc)   ADHOC=1 ;;
        --publish) PUBLIC=1 ;;
        --notes)   [ $# -ge 2 ] || die "--notes needs a file"; NOTES="$2"; shift ;;
        *) die "unknown option '$1' (see tools/release.sh help)" ;;
    esac
    shift
done
case "$cmd" in
    check)    check ;;
    dmg)      dmg "$ADHOC" ;;
    notarize) notarize ;;
    publish)  publish "$PUBLIC" "$NOTES" ;;
    all)      [ "$ADHOC" = 0 ] || die "--adhoc builds cannot be released"
              check; dmg 0; notarize; publish "$PUBLIC" "$NOTES" ;;
    flags)    [ "$F_DMG" = 1 ] || die "--notarize and --github need --dmg (or use the steps: see help)"
              if [ "$F_NOTARIZE" = 1 ] || [ "$F_GITHUB" = 1 ]; then [ "$ADHOC" = 0 ] || die "--adhoc builds cannot be notarized or released"; fi
              [ "$F_GITHUB" = 0 ] || [ "$F_NOTARIZE" = 1 ] || die "--github needs --notarize"
              dmg "$ADHOC"
              [ "$F_NOTARIZE" = 0 ] || notarize
              [ "$F_GITHUB" = 0 ] || publish "$PUBLIC" "$NOTES" ;;
    -h|--help|help) awk 'NR == 1 { next } /^#/ { sub(/^# ?/, ""); print; next } { exit }' "$0" ;;
    *) die "unknown step '$cmd' (check, dmg, notarize, publish, all, help)" ;;
esac
exit
}
