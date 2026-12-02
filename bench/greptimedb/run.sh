#!/usr/bin/env bash
# usage: bench/greptimedb/run.sh <dev|small|heavy> [fulltext|fulltext-sync]   (MEM=4g by default)
#   fulltext:      [wal] defaults: sync_write=false, fsync every sync_period=5s (OS-buffered at acknowledgment)
#   fulltext-sync: [wal] sync_write=true: the WAL file is synced after every write (disk-synced at acknowledgment)
# exit 1 when an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fulltext}
case "$VARIANT" in
  fulltext) SYNC=false ;;
  fulltext-sync) SYNC=true ;;
  *) echo "unknown variant $VARIANT" >&2; exit 1 ;;
esac
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=greptime/greptimedb:v1.3.1
NAME=tracestore-greptimedb
MEM=${MEM:-4g}

wait_ready() { for _ in $(seq 1 240); do curl -sf localhost:14000/health >/dev/null && return; sleep 0.5; done; echo "greptimedb not ready" >&2; exit 1; }

# A fresh container (an old one keeps its old memory limit, docs/agents/lessons.md) and an empty store.
docker rm -f "$NAME" >/dev/null 2>&1 || true
rm -rf "$HERE/.data" && mkdir -p "$HERE/.data"
# GreptimeDB >= 1.2 only lets COPY read local files below storage.copy_root; we point it at the read-only data mount.
# [wal] is a plain table, so the documented env override GREPTIMEDB_STANDALONE__<SECTION>__<KEY> sets it
# (https://docs.greptime.com/user-guide/deployments-administration/configuration/); run.mjs reads the effective value from GET /config.
docker run -d --name "$NAME" --memory "$MEM" -p 14000:4000 -p 14003:4003 \
  -e GREPTIMEDB_STANDALONE__STORAGE__COPY_ROOT=/data -e GREPTIMEDB_STANDALONE__WAL__SYNC_WRITE=$SYNC \
  -v "$HERE/standalone.toml:/etc/greptime/standalone.toml:ro" \
  -v "$HERE/.data:/greptimedb_data" -v "$HERE/../../data/$PROFILE:/data:ro" "$IMAGE" standalone start -c /etc/greptime/standalone.toml \
  --http-addr 0.0.0.0:4000 --rpc-bind-addr 0.0.0.0:4001 --mysql-addr 0.0.0.0:4002 --postgres-addr 0.0.0.0:4003 >/dev/null
trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
MEM=$MEM node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
