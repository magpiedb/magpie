#!/usr/bin/env bash
# usage: bench/clickhouse/run.sh <dev|small|heavy> <mastra|textindex|textindex-pos>
#   env: CLICKHOUSE_IMAGE (default the pin below), SERVER_MEM / SERVER_CPUS (the server lane, bench/lane.sh)
# exit 1 when an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:?variant}
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${CLICKHOUSE_IMAGE:-clickhouse/clickhouse-server:26.10.3.7@sha256:739e099abd1157390960a59e4532d21781d8fde57e6e4151cb920ea02c30b1ce}
# One store per variant (bench/fair-disk.mjs variantPaths): lib/ = /var/lib/clickhouse, log/ = /var/log/clickhouse-server
# (the image's config.xml writes its text logs there). The state file and the lane record are siblings, outside it.
export IMAGE

wait_ready() { for _ in $(seq 1 120); do curl -sf http://localhost:18123/ping >/dev/null && return; sleep 0.5; done; echo "clickhouse not ready" >&2; exit 1; }

# A fresh container (an old one keeps its old memory limit, docs/agents/lessons.md) and an empty store.
# A fresh run root (mktemp, bench/lane.sh): the store, the state files and the cidfiles are inside it. Its EXIT trap
# removes the containers of this run by the ids Docker wrote into its cidfiles, then the root, and only it.
fair_root_start "$HERE"
export LANE_FILE=$FAIR_STORE.lane.json
STORE=$FAIR_STORE
mkdir "$STORE"
mkdir -p "$STORE/lib" "$STORE/log"
CID=$(docker run -d --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" --ulimit nofile=262144:262144 -p 18123:8123 \
  -e CLICKHOUSE_SKIP_USER_SETUP=1 -v "$STORE/lib:/var/lib/clickhouse" -v "$STORE/log:/var/log/clickhouse-server" "$IMAGE")
lane_record "$CID" "$LANE_FILE"
export FAIR_CH_CONTAINER=$CID   # bench.mjs talks only to this container (it checks hostName() before any DDL)
wait_ready

node "$HERE/bench.mjs" ingest "$PROFILE" "$VARIANT"
fair_rest "$HERE" "$CID"   # the disk at rest: the container stopped gracefully, measured, started again (fresh server for the queries)
wait_ready
node "$HERE/bench.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
