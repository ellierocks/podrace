#!/usr/bin/env bash
# Deploys the Worker with the git hash of src, which /version serves and
# Tools/podrace/check-room-server.sh compares. Arguments go to wrangler.
set -euo pipefail
cd "$(dirname "$0")"

source=unknown
if git rev-parse HEAD:./src >/dev/null 2>&1; then
  if [ -n "$(git status --porcelain -- src)" ]; then
    echo "Commit the changes in src first, so the server can say which version it runs." >&2
    exit 1
  fi
  source=$(git rev-parse HEAD:./src)
fi
exec npx wrangler deploy --var "SOURCE:$source" "$@"
