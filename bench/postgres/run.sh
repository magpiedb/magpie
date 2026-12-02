#!/usr/bin/env bash
# usage: bench/postgres/run.sh <dev|small|heavy> [gin|gin-stored]   exit 1 when an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-gin}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=postgres:18.7
NAME=tracestore-postgres

wait_ready() { for _ in $(seq 1 120); do docker exec "$NAME" pg_isready -q -h localhost -U postgres && return; sleep 0.5; done; echo "postgres not ready" >&2; exit 1; }

# A fresh container and an empty data directory per run: an old container keeps its old memory limit (docs/agents/lessons.md).
docker rm -f "$NAME" >/dev/null 2>&1 || true
rm -rf "$HERE/.data" && mkdir -p "$HERE/.data"
docker run -d --name "$NAME" --memory 4g --shm-size 1g -p 15432:5432 -e POSTGRES_PASSWORD=bench \
  -v "$HERE/.data:/var/lib/postgresql" "$IMAGE" \
  -c shared_buffers=1GB -c work_mem=64MB -c maintenance_work_mem=1GB -c effective_cache_size=3GB -c max_wal_size=8GB >/dev/null
trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
