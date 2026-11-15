#!/usr/bin/env bash
# usage: bench/clickhouse/run.sh <dev|small|heavy> <mastra|textindex>
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:?variant}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=clickhouse/clickhouse-server:26.10.3.7
NAME=tracestore-clickhouse
mkdir -p "$HERE/.data"

wait_ready() { for _ in $(seq 1 120); do curl -sf http://localhost:18123/ping >/dev/null && return; sleep 0.5; done; echo "clickhouse not ready" >&2; exit 1; }

if ! docker container inspect "$NAME" >/dev/null 2>&1; then
  docker run -d --name "$NAME" --memory 6g --ulimit nofile=262144:262144 -p 18123:8123 \
    -e CLICKHOUSE_SKIP_USER_SETUP=1 -v "$HERE/.data:/var/lib/clickhouse" "$IMAGE" >/dev/null
else
  docker start "$NAME" >/dev/null
fi
wait_ready

node "$HERE/bench.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/bench.mjs" query "$PROFILE" "$VARIANT"
docker stop "$NAME" >/dev/null
