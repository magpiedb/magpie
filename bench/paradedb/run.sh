#!/usr/bin/env bash
# usage: bench/paradedb/run.sh <dev|small|heavy> [bm25]
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-bm25}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=paradedb/paradedb:0.27.1-pg18
NAME=tracestore-paradedb
mkdir -p "$HERE/.data"

wait_ready() { for _ in $(seq 1 120); do docker exec "$NAME" pg_isready -q -h localhost -U postgres && return; sleep 0.5; done; echo "postgres not ready" >&2; exit 1; }

if ! docker container inspect "$NAME" >/dev/null 2>&1; then
  docker run -d --name "$NAME" --memory "${MEM:-4g}" --shm-size 1g -p 15433:5432 -e POSTGRES_PASSWORD=bench \
    -v "$HERE/.data:/var/lib/postgresql" "$IMAGE" \
    -c shared_buffers=1GB -c work_mem=64MB -c maintenance_work_mem=1GB -c effective_cache_size=3GB -c max_wal_size=8GB >/dev/null
else
  docker start "$NAME" >/dev/null
fi
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
docker stop "$NAME" >/dev/null
