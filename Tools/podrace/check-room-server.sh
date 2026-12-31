#!/usr/bin/env bash
# Checks that Podrace's own room server runs this commit's Launcher/cloudflare/src. Merging doesn't
# deploy it (publish-beta.sh does), and an old one drops the fields it doesn't know: in December 2026 it dropped every
# room's mods for two days, so runs with mods wouldn't start.
#
#   Tools/podrace/check-room-server.sh [REF [URL]]
#
# `npm run deploy` stores the git hash of src in the Worker, which serves it at /version. A server
# that can't be reached only gets a warning, so an outage doesn't hold up a release.
set -euo pipefail

ref=${1:-HEAD}
url=${2:-https://podrace.podrace-room-server.workers.dev}

want=$(git rev-parse "$ref:Launcher/cloudflare/src")
if ! have=$(curl -fsS --retry 3 --retry-all-errors --max-time 15 "$url/version"); then
  echo "::warning::Couldn't ask $url which version it runs."
  exit 0
fi
if [ "$have" != "$want" ]; then
  echo "The room server is out of date: it doesn't run $ref's Launcher/cloudflare/src." >&2
  echo "Run 'npm ci && npm run deploy' in Launcher/cloudflare, then run this job again." >&2
  exit 1
fi
echo "The room server is up to date."
