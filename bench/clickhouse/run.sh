#!/usr/bin/env bash
# usage: bench/clickhouse/run.sh <dev|small|heavy> <mastra|textindex|textindex-pos>
#   env: CLICKHOUSE_IMAGE (default the pin below), SERVER_MEM / SERVER_CPUS (the server lane, bench/lane.sh)
# exit 1 when an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:?variant}
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${CLICKHOUSE_IMAGE:-clickhouse/clickhouse-server:26.10.3.7}
NAME=$(lane_name clickhouse)   # the run id is in the name: two runs never share one
# One store per variant (bench/fair-disk.mjs variantPaths): lib/ = /var/lib/clickhouse, log/ = /var/log/clickhouse-server
# (the image's config.xml writes its text logs there). The state file and the lane record are siblings, outside it.
export IMAGE

wait_ready() { for _ in $(seq 1 120); do curl -sf http://localhost:18123/ping >/dev/null && return; sleep 0.5; done; echo "clickhouse not ready" >&2; exit 1; }

# A fresh container (an old one keeps its old memory limit, docs/agents/lessons.md) and an empty store.
# Ownership first, before any file or container changes (review B1, B2): the name must be free or of this run, and the
# store's owner record is checked (bench/fair-store.mjs: a store of another live run is refused, exit 3, not touched).
lane_free_name "$NAME"
STORE=$(FAIR_STORE_PID=$$ node "$HERE/../fair-store.mjs" acquire "$HERE" "$PROFILE" "$VARIANT") || exit $?
export FAIR_STORE=$STORE LANE_FILE=$STORE.lane.json
trap lane_trap EXIT
mkdir -p "$STORE/lib" "$STORE/log"
docker run -d --name "$NAME" "${LANE_ARGS[@]}" --ulimit nofile=262144:262144 -p 18123:8123 \
  -e CLICKHOUSE_SKIP_USER_SETUP=1 -v "$STORE/lib:/var/lib/clickhouse" -v "$STORE/log:/var/log/clickhouse-server" "$IMAGE" >/dev/null
lane_record "$NAME" "$LANE_FILE"
wait_ready

node "$HERE/bench.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/bench.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
