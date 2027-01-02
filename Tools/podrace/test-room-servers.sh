#!/usr/bin/env bash
# Checks both room servers, the Worker (Launcher/cloudflare) and podrace-server, with the same tests:
#
#   Tools/podrace/test-room-servers.sh
#
# Needs npm, Node 22.18 or newer and cargo. Leaves nothing running, and uses no real room server.
#
# The limit on wrong room codes goes by the client's address, and here every client is this machine,
# which neither server limits. `wrangler dev` takes the address a test sends (--dev), so the Worker
# is tried through test/protocol.mjs; podrace-server has the same tests in its own (cargo test).
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$PWD
work=$(mktemp -d)
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; rm -rf "$work"' EXIT
worker=127.0.0.1:18787 server=127.0.0.1:18788
export WRANGLER_SEND_METRICS=false CI=1

cargo build --locked --manifest-path Launcher/Cargo.toml -p podrace-server &
build=$!
cd Launcher/cloudflare
npm ci --no-audit --no-fund
npm run check
node_modules/.bin/wrangler dev --ip "${worker%:*}" --port "${worker#*:}" --persist-to "$work/worker" >"$work/worker.log" 2>&1 &
pids+=($!)
wait "$build"
"${CARGO_TARGET_DIR:-$root/Launcher/target}/debug/podrace-server" "$server" >"$work/server.log" 2>&1 &
pids+=($!)
for _ in $(seq 120); do
  curl -fsS -o /dev/null --max-time 1 "http://$worker/version" 2>/dev/null && break
  sleep 0.5
done

# The tests wait more than they work, so they run at once.
failed=
tests=()
start() {
  local name=$1
  shift
  "$@" >"$work/$name.txt" 2>&1 &
  tests+=("$name:$!")
}
start worker-guesses node test/guesses.mjs
start worker-limits node test/limits.mjs
start worker-protocol node test/protocol.mjs --dev "ws://$worker"
start worker-live node test/live.mjs --dev "ws://$worker"
start worker-shaders node test/shaders.mjs "http://$worker"
start server-protocol node test/protocol.mjs "ws://$server"
start server-live node test/live.mjs "ws://$server"
start server-tests cargo test --locked --manifest-path "$root/Launcher/Cargo.toml" -p podrace-server
for test in "${tests[@]}"; do
  if wait "${test#*:}"; then result=passed; else result=FAILED failed=1; fi
  echo "== ${test%:*} $result"
  cat "$work/${test%:*}.txt"
done
if [ -n "$failed" ]; then
  tail -n 30 "$work/worker.log" "$work/server.log"
  exit 1
fi
