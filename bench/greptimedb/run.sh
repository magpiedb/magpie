#!/usr/bin/env bash
# usage: bench/greptimedb/run.sh <dev|small|heavy> [fulltext]   (MEM=4g by default)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fulltext}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=greptime/greptimedb:v1.3.1
NAME=tracestore-greptimedb
MEM=${MEM:-4g}
mkdir -p "$HERE/.data"

wait_ready() { for _ in $(seq 1 240); do curl -sf localhost:14000/health >/dev/null && return; sleep 0.5; done; echo "greptimedb not ready" >&2; exit 1; }

docker rm -f "$NAME" >/dev/null 2>&1 || true
rm -rf "$HERE/.data" && mkdir -p "$HERE/.data"   # ingest goes into an empty store
# GreptimeDB >= 1.2 only lets COPY read local files below storage.copy_root; we point it at the read-only data mount.
start() {
  docker run -d --name "$NAME" --memory "$MEM" -p 14000:4000 -p 14003:4003 \
    -e GREPTIMEDB_STANDALONE__STORAGE__COPY_ROOT=/data -v "$HERE/standalone.toml:/etc/greptime/standalone.toml:ro" \
    -v "$HERE/.data:/greptimedb_data" -v "$HERE/../../data/$PROFILE:/data:ro" "$IMAGE" standalone start -c /etc/greptime/standalone.toml \
    --http-addr 0.0.0.0:4000 --rpc-bind-addr 0.0.0.0:4001 --mysql-addr 0.0.0.0:4002 --postgres-addr 0.0.0.0:4003 >/dev/null
}
start
wait_ready
trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
