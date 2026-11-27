#!/usr/bin/env bash
# Release build for nogoji (macOS, Apple Silicon, self-signed, no notarization).
#
#   tools/release_build.sh                 # build, verify, launch-check
#   tools/release_build.sh --allow-dirty   # allow uncommitted changes / untracked files
#
# Env: NOGOJI_SIGNING_IDENTITY (default "nogoji release"), the name of a
# code-signing certificate in the login keychain.
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"

ID="${NOGOJI_SIGNING_IDENTITY:-nogoji release}"
TARGET="aarch64-apple-darwin"
EXPIRY_WARN_DAYS=365
# Compressed, read-only dmg formats (hdiutil imageinfo "Format:").
DMG_FORMATS=" UDZO ULFO ULMO UDBZ "

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CONF="$ROOT/app/src-tauri/tauri.conf.json"
BUNDLE="$ROOT/app/src-tauri/target/$TARGET/release/bundle"

allow_dirty=0
case "${1:-}" in
  "") ;;
  --allow-dirty) allow_dirty=1 ;;
  *) echo "usage: $0 [--allow-dirty]" >&2; exit 2 ;;
esac

step() { printf '\n== %s\n' "$*"; }
fail() { echo "FAIL: $*" >&2; exit 1; }

# Detach the dmg (if mounted) and remove the mount point, even on failure.
# Runs once, on EXIT; INT and TERM exit, which triggers it.
MOUNT=""
MOUNTED=0
cleanup() {
  if [[ $MOUNTED -eq 1 ]]; then
    hdiutil detach "$MOUNT" -quiet || hdiutil detach "$MOUNT" -force -quiet || true
    MOUNTED=0
  fi
  if [[ -n "$MOUNT" ]]; then
    rmdir "$MOUNT" 2>/dev/null || true
    MOUNT=""
  fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Sets SIGN_SHA1 to the SHA-1 of the one valid code-signing identity whose
# name contains $ID. codesign picks an identity by part of its name, so every
# such identity counts. Never prints a name other than $ID.
pick_identity() {
  local listing matches count
  [[ -n "$ID" ]] || fail "NOGOJI_SIGNING_IDENTITY is empty"
  listing="$(security find-identity -v -p codesigning)" || fail "security find-identity failed"
  matches="$(NOGOJI_ID="$ID" awk '
    match($0, /".*"/) {
      if (index(substr($0, RSTART + 1, RLENGTH - 2), ENVIRON["NOGOJI_ID"]) > 0) print $2
    }' <<<"$listing")"
  count="$(grep -c . <<<"$matches" || true)"
  [[ "$count" -ge 1 ]] || fail "no valid code-signing identity named \"$ID\" in the keychain (see app/RELEASE.md)"
  [[ "$count" -eq 1 ]] || fail "\"$ID\" matches $count identities; codesign would be ambiguous. Remove the extras."
  [[ "$matches" =~ ^[0-9A-Fa-f]{40}$ ]] || fail "could not read the SHA-1 of \"$ID\""
  SIGN_SHA1="$matches"
}

# Sets CERT_PEM to the certificate whose SHA-1 is SIGN_SHA1 (the identity
# codesign will use), among the certificates whose name contains $ID.
pick_certificate() {
  local certs
  certs="$(security find-certificate -a -c "$ID" -Z -p)" || fail "security find-certificate failed"
  CERT_PEM="$(NOGOJI_SHA1="$SIGN_SHA1" awk '
    /^SHA-1 hash:/ { current = toupper($3); next }
    /-----BEGIN CERTIFICATE-----/ { keep = (current == toupper(ENVIRON["NOGOJI_SHA1"])) }
    keep { print }
    /-----END CERTIFICATE-----/ { if (keep) exit; current = "" }' <<<"$certs")"
  [[ -n "$CERT_PEM" ]] || fail "no certificate with the SHA-1 of the \"$ID\" identity"
}

check_expiry() {
  echo "expires:  $(openssl x509 -noout -enddate <<<"$CERT_PEM" | cut -d= -f2)"
  openssl x509 -noout -checkend 0 <<<"$CERT_PEM" >/dev/null || fail "the certificate has expired"
  if ! openssl x509 -noout -checkend $((EXPIRY_WARN_DAYS * 86400)) <<<"$CERT_PEM" >/dev/null; then
    echo "WARNING: the certificate expires within $EXPIRY_WARN_DAYS days. A new certificate means users grant Accessibility again." >&2
  fi
}

# Prints the CDHash of a signed bundle.
cdhash() {
  local info hash
  info="$(codesign -dvvv "$1" 2>&1)" || fail "codesign -dvvv failed for $1"
  hash="$(awk -F= '$1 == "CDHash" { print $2; exit }' <<<"$info")"
  [[ -n "$hash" ]] || fail "no CDHash for $1"
  echo "$hash"
}

# ---- 1. Preflight: signing identity --------------------------------------
step "Signing identity"
pick_identity
echo "identity: $ID"
pick_certificate
check_expiry

# ---- 2. Clean worktree (everything except spikes/) -------------------------
step "Git worktree"
DIRTY=0
if [[ -n "$(git -C "$ROOT" status --porcelain -- . ':(exclude)spikes')" ]]; then
  DIRTY=1
  if [[ $allow_dirty -eq 1 ]]; then
    echo "WARNING: uncommitted changes or untracked files outside spikes/ (--allow-dirty)" >&2
  else
    fail "uncommitted changes or untracked files outside spikes/. Commit them, or pass --allow-dirty."
  fi
else
  echo "clean"
fi
# Taken once, so the printed commit is the one that was built.
COMMIT="$(git -C "$ROOT" rev-parse HEAD)"
echo "commit: ${COMMIT:0:7}"

# ---- 3. Preflight: no running nogoji ---------------------------------------
step "Running nogoji"
pgrep_status=0
pgrep -x nogoji >/dev/null || pgrep_status=$?
case $pgrep_status in
  0) fail "quit nogoji first (the launch check needs it stopped)" ;;
  1) echo "not running" ;;
  *) fail "pgrep failed (status $pgrep_status)" ;;
esac

# ---- 3b. Preflight: files for the launch check ------------------------------
# The two models and the dictionary the launch check (step 7) links in.
# Checked now, so a missing one fails in seconds instead of after the build.
step "Launch check files"
python3 "$ROOT/tools/launch_check.py" --check-sources || fail "the launch check is missing files (see above)"

# ---- 4. Build ---------------------------------------------------------------
step "Build"
# Drop old outputs so a stale .app or .dmg can never be picked up.
rm -rf "$BUNDLE/macos" "$BUNDLE/dmg"
(cd "$ROOT/app" && APPLE_SIGNING_IDENTITY="$ID" pnpm tauri build --bundles app,dmg --target "$TARGET")

# ---- 5. Locate outputs ------------------------------------------------------
step "Outputs"
APP="$BUNDLE/macos/nogoji.app"
[[ -d "$APP" ]] || fail "$APP not found"
dmgs=("$BUNDLE"/dmg/*.dmg)
[[ ${#dmgs[@]} -eq 1 && -f "${dmgs[0]}" ]] || fail "expected exactly one .dmg in $BUNDLE/dmg"
DMG="${dmgs[0]}"
echo "app: $APP"
echo "dmg: $DMG"

# ---- 6. Verify --------------------------------------------------------------
step "codesign"
codesign --verify --deep --strict --verbose=2 "$APP"
codesign -d -r- "$APP" 2>&1 | grep -E '^designated' || fail "no designated requirement"
authority="$(codesign -dvv "$APP" 2>&1 | grep -m1 '^Authority=' || true)"
echo "$authority"
[[ "$authority" == "Authority=$ID" ]] || fail "Authority is not \"$ID\" (self-signed leaf expected)"

step "dmg contents"
imageinfo="$(hdiutil imageinfo "$DMG")" || fail "hdiutil imageinfo failed"
format="$(awk '$1 == "Format:" { print $2; exit }' <<<"$imageinfo")"
[[ -n "$format" && "$DMG_FORMATS" == *" $format "* ]] || fail "the dmg format is \"$format\", not a compressed read-only one (UDZO, ULFO, ULMO, UDBZ)"
MOUNT="$(mktemp -d "${TMPDIR:-/tmp}/nogoji-dmg.XXXXXX")"
hdiutil attach -nobrowse -readonly -mountpoint "$MOUNT" "$DMG" >/dev/null
MOUNTED=1
[[ -d "$MOUNT/nogoji.app" ]] || fail "the dmg has no nogoji.app"
[[ -L "$MOUNT/Applications" ]] || fail "the dmg has no Applications link"
codesign --verify --deep --strict "$MOUNT/nogoji.app" || fail "the nogoji.app in the dmg fails codesign --verify"
app_cdhash="$(cdhash "$APP")"
dmg_cdhash="$(cdhash "$MOUNT/nogoji.app")"
[[ "$app_cdhash" == "$dmg_cdhash" ]] || fail "the nogoji.app in the dmg differs from $APP (CDHash $dmg_cdhash vs $app_cdhash)"
echo "ok: format $format, nogoji.app + Applications link, same CDHash as the .app ($app_cdhash)"
hdiutil detach "$MOUNT" -quiet
MOUNTED=0

step "app contents"
[[ -f "$APP/Contents/Resources/THIRD_PARTY_NOTICES.txt" ]] || fail "THIRD_PARTY_NOTICES.txt is missing from the .app"
echo "ok: THIRD_PARTY_NOTICES.txt"
conf_version="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$CONF")"
plist_version="$(plutil -extract CFBundleShortVersionString raw "$APP/Contents/Info.plist")"
[[ "$conf_version" == "$plist_version" ]] || fail "version mismatch: tauri.conf.json=$conf_version Info.plist=$plist_version"
echo "ok: version $plist_version"

step "Gatekeeper (information only)"
# A rejection is expected: the app is self-signed and not notarized.
spctl --assess --type execute -vv "$APP" || echo "(rejected, as expected without notarization)"

# ---- 7. Launch check on the release binary ---------------------------------
step "Launch check"
exe="$(plutil -extract CFBundleExecutable raw "$APP/Contents/Info.plist")"
python3 "$ROOT/tools/launch_check.py" --no-build --binary "$APP/Contents/MacOS/$exe"

# ---- 8. Checksum ------------------------------------------------------------
step "Checksum"
(cd "$(dirname "$DMG")" && shasum -a 256 "$(basename "$DMG")" > SHA256SUMS.txt)
size="$(stat -f %z "$DMG")"
if [[ $DIRTY -eq 1 ]]; then COMMIT="$COMMIT (dirty)"; fi
echo "commit: $COMMIT"
echo "dmg:    $DMG"
echo "size:   $size bytes ($((size / 1048576)) MiB)"
echo "sha256: $(cut -d' ' -f1 "$(dirname "$DMG")/SHA256SUMS.txt")"
echo "sums:   $(dirname "$DMG")/SHA256SUMS.txt"
