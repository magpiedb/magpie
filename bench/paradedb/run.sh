#!/usr/bin/env bash
# usage: bench/paradedb/run.sh <dev|small|heavy> [bm25]   env MEM=4g, RESULTS=<dir>
# Exit 1 when a query answer is wrong (the result file is written first).
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-bm25}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=paradedb/paradedb:0.27.1-pg18
NAME=tracestore-paradedb
MEM=${MEM:-4g}
export MEM IMAGE

wait_ready() { for _ in $(seq 1 120); do docker exec "$NAME" pg_isready -q -h localhost -U postgres && return; sleep 0.5; done; echo "postgres not ready" >&2; exit 1; }
trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT

# A new container and an empty data directory for every run: no stale --memory (docs/agents/lessons.md), no old WAL in the store size.
docker rm -f "$NAME" >/dev/null 2>&1 || true
rm -rf "$HERE/.data"; mkdir -p "$HERE/.data"
# fsync and synchronous_commit stay at their defaults (on): a commit is acknowledged after its WAL is flushed (https://www.postgresql.org/docs/18/runtime-config-wal.html).
docker run -d --name "$NAME" --memory "$MEM" --shm-size 1g -p 15433:5432 -e POSTGRES_PASSWORD=bench \
  -v "$HERE/.data:/var/lib/postgresql" "$IMAGE" \
  -c shared_buffers=1GB -c work_mem=64MB -c maintenance_work_mem=1GB -c effective_cache_size=3GB -c max_wal_size=8GB >/dev/null
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
