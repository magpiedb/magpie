#!/usr/bin/env bash
# usage: bench/clickhouse/run.sh <dev|small|heavy> <mastra|textindex|textindex-pos>
# exit 1 when an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:?variant}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=clickhouse/clickhouse-server:26.10.3.7
NAME=tracestore-clickhouse

wait_ready() { for _ in $(seq 1 120); do curl -sf http://localhost:18123/ping >/dev/null && return; sleep 0.5; done; echo "clickhouse not ready" >&2; exit 1; }

# A fresh container (an old one keeps its old memory limit, docs/agents/lessons.md) and an empty data path,
# so that the store size counts this run only.
docker rm -f "$NAME" >/dev/null 2>&1 || true
rm -rf "$HERE/.data" && mkdir -p "$HERE/.data"
docker run -d --name "$NAME" --memory 6g --ulimit nofile=262144:262144 -p 18123:8123 \
  -e CLICKHOUSE_SKIP_USER_SETUP=1 -v "$HERE/.data:/var/lib/clickhouse" "$IMAGE" >/dev/null
trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT
wait_ready

node "$HERE/bench.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/bench.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
