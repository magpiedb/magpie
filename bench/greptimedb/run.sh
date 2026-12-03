#!/usr/bin/env bash
# usage: bench/greptimedb/run.sh <dev|small|heavy> [fulltext|fulltext-sync]
#   env: GREPTIMEDB_IMAGE (default the pin below), SERVER_MEM / SERVER_CPUS (the server lane, bench/lane.sh)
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
. "$HERE/../lane.sh"
IMAGE=${GREPTIMEDB_IMAGE:-greptime/greptimedb:v1.3.1}
NAME=$(lane_name greptimedb)   # the run id is in the name: two runs never share one
# One store per variant (bench/fair-disk.mjs variantPaths) = storage.data_home /greptimedb_data (data/, wal/, metadata/ and the
# log files in logs/ below it by default). State file and lane record are siblings, outside it.
export IMAGE

wait_ready() { for _ in $(seq 1 240); do curl -sf localhost:14000/health >/dev/null && return; sleep 0.5; done; echo "greptimedb not ready" >&2; exit 1; }

# A fresh container (an old one keeps its old memory limit, docs/agents/lessons.md) and an empty store.
# Ownership first, before any file or container changes (review B1, B2): the name must be free or of this run, and the
# store's owner record is checked (bench/fair-store.mjs: a store of another live run is refused, exit 3, not touched).
lane_free_name "$NAME"
STORE=$(FAIR_STORE_PID=$$ node "$HERE/../fair-store.mjs" acquire "$HERE" "$PROFILE" "$VARIANT") || exit $?
export FAIR_STORE=$STORE LANE_FILE=$STORE.lane.json
trap lane_trap EXIT
# GreptimeDB >= 1.2 only lets COPY read local files below storage.copy_root; we point it at the read-only data mount.
# [wal] is a plain table, so the documented env override GREPTIMEDB_STANDALONE__<SECTION>__<KEY> sets it
# (https://docs.greptime.com/user-guide/deployments-administration/configuration/); run.mjs reads the effective value from GET /config.
docker run -d --name "$NAME" "${LANE_ARGS[@]}" -p 14000:4000 -p 14003:4003 \
  -e GREPTIMEDB_STANDALONE__STORAGE__COPY_ROOT=/data -e GREPTIMEDB_STANDALONE__WAL__SYNC_WRITE=$SYNC \
  -v "$HERE/standalone.toml:/etc/greptime/standalone.toml:ro" \
  -v "$STORE:/greptimedb_data" -v "$HERE/../../data/$PROFILE:/data:ro" "$IMAGE" standalone start -c /etc/greptime/standalone.toml \
  --http-addr 0.0.0.0:4000 --rpc-bind-addr 0.0.0.0:4001 --mysql-addr 0.0.0.0:4002 --postgres-addr 0.0.0.0:4003 >/dev/null
lane_record "$NAME" "$LANE_FILE"
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
