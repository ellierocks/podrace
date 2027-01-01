#!/bin/bash
# Puts Podrace for Wii in OUTDIR/wii: boot.dol, meta.xml and icon.png, which the launcher copies to
# apps/podrace on an SD card (Launcher/podrace/src/sd_cards.rs). It is built in
# https://github.com/ellierocks/Nintendont, where a tag wii-N publishes this zip. The release is
# pinned by SHA-256.
#   Tools/podrace/fetch-wii-app.sh OUTDIR
set -euo pipefail
OUT="${1:?usage: fetch-wii-app.sh OUTDIR}"
VERSION=6
SHA256=b27eb15ae28609ff97e1ff120c7b45b3f7d227c317eac513d948522d9e7e09cf
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
curl -fsSL --retry 3 -o "$TMP/podrace-wii.zip" \
  "https://github.com/ellierocks/Nintendont/releases/download/wii-$VERSION/podrace-wii.zip"
echo "$SHA256  $TMP/podrace-wii.zip" | sha256sum -c - >/dev/null
unzip -q "$TMP/podrace-wii.zip" -d "$TMP"
# The launcher tells an older one on a card by this number.
grep -q "<version>$VERSION</version>" "$TMP/apps/podrace/meta.xml"
mkdir -p "$OUT/wii"
install -m 644 "$TMP/apps/podrace/"{boot.dol,meta.xml,icon.png} "$OUT/wii/"
echo "Podrace for Wii $VERSION in $OUT/wii"
