#!/usr/bin/env bash
# Renders headless PNG previews of the launcher without opening a window, for quick local and agent
# visual checks: every page for both games (page_NAME_gc|pc_SIZE.png), open menus (menu_NAME.png) and single
# cards in the states a page rarely shows. PODRACE_UI_PAGE=play,mods renders only those pages' previews.
#
#   Tools/podrace/preview-launcher-ui.sh [OUT_DIR]
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-/tmp/podrace-ui-preview}"
FILTER=render_${PODRACE_UI_PAGE:+page_previews}
# Optimised, or drawing every page takes minutes.
PODRACE_UI_SNAPSHOT_DIR="$OUT" cargo test \
  --config 'profile.dev.opt-level=2' --manifest-path "$ROOT/Launcher/Cargo.toml" \
  -p podrace "${FILTER}" -- --ignored --nocapture
ls -lh "$OUT"/*.png
