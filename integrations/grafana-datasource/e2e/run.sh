#!/usr/bin/env bash
# The whole end-to-end test of the Magpie data source, with one command (from the repo root or anywhere):
#
#   integrations/grafana-datasource/e2e/run.sh                 # Grafana 13.4.0 and 12.3.0
#   GRAFANA_VERSIONS="13.4.0" integrations/grafana-datasource/e2e/run.sh
#
# It builds magpie-server from this checkout and the plugin, starts two servers on 127.0.0.1 (one with API keys, one
# with tenants), sends them made-up agent traces (e2e/traffic.py), then for each Grafana version: starts Grafana in
# Docker with the plugin loaded unsigned, runs e2e/checks.py (every query type through /api/ds/query against the Magpie
# API, "Save & test", an alert rule, the dashboard) and the Playwright tests (tests/), and removes the container.
# Needs: Docker, Go, Node (npm ci done), Rust, Python 3. SKIP_BUILD=1 uses the builds that are there.
# SCREENSHOTS=1 also writes the screenshots of the docs (on the first version only).
# Exit code 0 only when every check and test passed on every version.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PLUGIN="$(cd "$HERE/.." && pwd)"
REPO="$(cd "$PLUGIN/../.." && pwd)"
PLUGIN_ID=magpiedb-magpie-datasource
VERSIONS=${GRAFANA_VERSIONS:-"13.4.0 12.3.0"}
WORK="$(mktemp -d "${TMPDIR:-/tmp}/magpie-grafana-e2e.XXXXXX")"
PIDS=()
CIDS=()

cleanup() {
  for c in "${CIDS[@]:-}"; do [ -n "$c" ] && docker rm -f "$c" >/dev/null 2>&1 || true; done
  for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done
  for p in "${PIDS[@]:-}"; do [ -n "$p" ] && wait "$p" 2>/dev/null || true; done
  rm -rf "$WORK"
}
trap cleanup EXIT INT TERM

log() { printf '== %s\n' "$*"; }

# ---------------------------------------------------------------- build
if [ "${SKIP_BUILD:-}" != 1 ]; then
  log "build magpie-server (release)"
  if [ "$(uname)" = Darwin ] && [ -d /Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk ]; then
    export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
  fi
  (cd "$REPO" && cargo build --release -p magpie-server)
  log "build the plugin (frontend, and the backend for Linux in Docker)"
  (cd "$PLUGIN" && npm run build)
  (cd "$PLUGIN" && PATH="$(go env GOPATH)/bin:$PATH" mage build:linux build:linuxARM64)
fi
SERVER="${CARGO_TARGET_DIR:-$REPO/target}/release/magpie-server"
[ -x "$SERVER" ] || { echo "no $SERVER: build it (cargo build --release -p magpie-server)"; exit 1; }
[ -f "$PLUGIN/dist/plugin.json" ] || { echo "no $PLUGIN/dist: build the plugin (npm run build; mage)"; exit 1; }
case "$(docker info --format '{{.Architecture}}')" in
  aarch64|arm64) BIN=gpx_magpie_linux_arm64 ;;
  *) BIN=gpx_magpie_linux_amd64 ;;
esac
[ -x "$PLUGIN/dist/$BIN" ] || { echo "no $PLUGIN/dist/$BIN: run mage build:linux build:linuxARM64"; exit 1; }

# ---------------------------------------------------------------- magpie-server
# start <name> <flags...>: starts a server on 127.0.0.1:0 and writes its HTTP address (from its start line) to
# $WORK/<name>.url. Not in a $(...): the PID must reach the cleanup.
start() {
  local name=$1; shift
  "$SERVER" "$@" --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 --allowed-host host.docker.internal \
    >"$WORK/$name.out" 2>"$WORK/$name.err" &
  PIDS+=($!)
  for _ in $(seq 1 100); do
    if grep -o 'query API on http://127\.0\.0\.1:[0-9]*' "$WORK/$name.err" 2>/dev/null | head -1 | sed 's/query API on //' >"$WORK/$name.url" \
      && [ -s "$WORK/$name.url" ]; then
      return 0
    fi
    sleep 0.1
  done
  echo "magpie-server $name did not start:" >&2; cat "$WORK/$name.err" >&2; return 1
}

log "keys"
"$SERVER" keygen --tenant default --rights read,write >"$WORK/keys.jsonl" 2>"$WORK/write.key.txt"
"$SERVER" keygen --tenant default --rights read >>"$WORK/keys.jsonl" 2>"$WORK/read.key.txt"
grep -o 'mgp_[A-Za-z0-9_-]*' "$WORK/write.key.txt" | head -1 >"$WORK/write.key"
grep -o 'mgp_[A-Za-z0-9_-]*' "$WORK/read.key.txt" | head -1 >"$WORK/read.key"
chmod 600 "$WORK"/*.key

log "start magpie-server with keys, and one with tenants (trusted-header)"
start keys --dir "$WORK/store" --auth keys --keys-file "$WORK/keys.jsonl"
start tenants --tenants-dir "$WORK/tenants" --auth trusted-header
MAGPIE=$(cat "$WORK/keys.url")
MAGPIE_TENANTS=$(cat "$WORK/tenants.url")
echo "keys: $MAGPIE  tenants: $MAGPIE_TENANTS  ($("$SERVER" --version | head -1))"

log "send the made-up traces"
NOW=$(python3 -c 'import time; print(int(time.time() * 1000))')
python3 "$HERE/traffic.py" --url "$MAGPIE" --key "$(cat "$WORK/write.key")" --now-ms "$NOW" >"$WORK/summary.json"
python3 "$HERE/traffic.py" --url "$MAGPIE_TENANTS" --tenant acme --traces 6 --seed acme --now-ms "$NOW" >"$WORK/summary-acme.json"
python3 -c 'import json,sys; s=json.load(open(sys.argv[1])); print({k: s[k] for k in ("traces","spans","failedTraces","costNanos")})' "$WORK/summary.json"

# The provisioning folder of the container: the examples of the plugin and the e2e data sources.
mkdir -p "$WORK/provisioning/datasources" "$WORK/provisioning/dashboards" "$WORK/provisioning/plugins" "$WORK/provisioning/alerting"
cp "$PLUGIN/provisioning/datasources/"*.yaml "$HERE/provisioning/datasources/"*.yaml "$WORK/provisioning/datasources/"
cp "$PLUGIN/provisioning/dashboards/"*.yaml "$WORK/provisioning/dashboards/"

port_of() { docker port "$1" 3000/tcp | head -1 | sed 's/.*://'; }
host_port() { echo "$1" | sed 's/.*://'; }

STATUS=0
FIRST=1
for V in $VERSIONS; do
  log "Grafana $V"
  CID=$(docker run -d --rm -p 127.0.0.1::3000 \
    --add-host host.docker.internal:host-gateway \
    -e GF_PLUGINS_ALLOW_LOADING_UNSIGNED_PLUGINS=$PLUGIN_ID \
    -e GF_SECURITY_ADMIN_PASSWORD=admin \
    -e GF_ANALYTICS_REPORTING_ENABLED=false -e GF_ANALYTICS_CHECK_FOR_UPDATES=false -e GF_NEWS_NEWS_FEED_ENABLED=false \
    -e "MAGPIE_URL=http://host.docker.internal:$(host_port "$MAGPIE")" \
    -e "MAGPIE_API_KEY=$(cat "$WORK/read.key")" \
    -e "MAGPIE_TENANTS_URL=http://host.docker.internal:$(host_port "$MAGPIE_TENANTS")" \
    -v "$PLUGIN/dist:/var/lib/grafana/plugins/$PLUGIN_ID:ro" \
    -v "$WORK/provisioning:/etc/grafana/provisioning:ro" \
    "grafana/grafana:$V")
  CIDS+=("$CID")
  G="http://127.0.0.1:$(port_of "$CID")"
  for _ in $(seq 1 120); do
    curl -sf "$G/api/health" >/dev/null 2>&1 && curl -sf -u admin:admin "$G/api/plugins/$PLUGIN_ID/settings" >/dev/null 2>&1 && break
    sleep 1
  done
  if ! curl -sf -u admin:admin "$G/api/plugins/$PLUGIN_ID/settings" >/dev/null; then
    echo "Grafana $V did not load the plugin:"; docker logs "$CID" 2>&1 | grep -i -E 'plugin|error' | tail -20
    STATUS=1
  else
    docker logs "$CID" 2>&1 | grep -i "$PLUGIN_ID" | grep -i -E 'unsigned|error|warn' | head -5 || true
    log "checks on Grafana $V ($G)"
    if ! GRAFANA="$G" MAGPIE="$MAGPIE" MAGPIE_TENANTS="$MAGPIE_TENANTS" READ_KEY_FILE="$WORK/read.key" \
      SUMMARY="$WORK/summary.json" SUMMARY_ACME="$WORK/summary-acme.json" python3 "$HERE/checks.py"; then
      STATUS=1
    fi
    log "Playwright on Grafana $V"
    SHOTS=""
    if [ "${SCREENSHOTS:-}" = 1 ] && [ "$FIRST" = 1 ]; then SHOTS=1; fi
    if ! (cd "$PLUGIN" && GRAFANA_URL="$G" GRAFANA_VERSION="$V" E2E_SUMMARY="$WORK/summary.json" \
      E2E_MAGPIE_URL_FROM_GRAFANA="http://host.docker.internal:$(host_port "$MAGPIE")" E2E_READ_KEY_FILE="$WORK/read.key" \
      E2E_SCREENSHOTS="$SHOTS" npx playwright test --reporter=list --workers=2 ${E2E_PW_ARGS:-}); then
      STATUS=1
    fi
    if docker logs "$CID" 2>&1 | grep -i 'level=error' | grep -i -E "$PLUGIN_ID|magpie" | head -5 | grep -q .; then
      echo "Grafana $V logged errors of the plugin:"; docker logs "$CID" 2>&1 | grep -i 'level=error' | grep -i -E "$PLUGIN_ID|magpie" | head -5
    fi
  fi
  docker rm -f "$CID" >/dev/null
  CIDS=("${CIDS[@]/$CID}")
  FIRST=0
done

if [ "$STATUS" = 0 ]; then log "e2e passed on Grafana $VERSIONS"; else log "e2e FAILED (see above)"; fi
exit "$STATUS"
