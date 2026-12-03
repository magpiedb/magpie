#!/usr/bin/env bash
# usage: bench/paradedb/run.sh <dev|small|heavy> [bm25]   exit 1 when a query answer is wrong (the result file is written first)
# env: SERVER_MEM, SERVER_CPUS (bench/lane.sh), PARADEDB_IMAGE (default paradedb/paradedb:0.27.1-pg18), RESULTS=<dir>
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-bm25}
case "$VARIANT" in bm25) ;; *) echo "unknown variant $VARIANT" >&2; exit 1 ;; esac
case "$PROFILE" in ''|*[!A-Za-z0-9_-]*) echo "bad profile $PROFILE" >&2; exit 1 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${PARADEDB_IMAGE:-paradedb/paradedb:0.27.1-pg18}
NAME=$(lane_name paradedb)   # the run id is in the name: two runs never share one
MIB=$(lane_mib)
export IMAGE

wait_ready() { for _ in $(seq 1 120); do docker exec "$NAME" pg_isready -q -h localhost -U postgres && return; sleep 0.5; done; echo "postgres not ready" >&2; exit 1; }

# A new container and an empty store per run: no stale limits (docs/agents/lessons.md), no old WAL in the store.
# Ownership first, before any file or container changes (review B1, B2): the name must be free or of this run, and the
# store's owner record is checked (bench/fair-store.mjs: a store of another live run is refused, exit 3, not touched).
lane_free_name "$NAME"
STORE=$(FAIR_STORE_PID=$$ node "$HERE/../fair-store.mjs" acquire "$HERE" "$PROFILE" "$VARIANT") || exit $?
export FAIR_STORE=$STORE LANE_FILE=$STORE.lane.json
trap lane_trap EXIT
# The store root is /var/lib/postgresql; PGDATA is below it (run.mjs reads SHOW data_directory through bench/postgres/disk.mjs).
# fsync and synchronous_commit stay at their defaults (on): a commit is acknowledged after its WAL is flushed (https://www.postgresql.org/docs/18/runtime-config-wal.html).
# Same budgets as bench/postgres: shared_buffers = 1/4 and effective_cache_size = 3/4 of the lane (1GB / 3GB at 4g), the rest unchanged.
docker run -d --name "$NAME" "${LANE_ARGS[@]}" --shm-size 1g -p 15433:5432 -e POSTGRES_PASSWORD=bench \
  -v "$STORE:/var/lib/postgresql" "$IMAGE" \
  -c shared_buffers=$((MIB / 4))MB -c work_mem=64MB -c maintenance_work_mem=1GB -c effective_cache_size=$((MIB * 3 / 4))MB -c max_wal_size=8GB >/dev/null
lane_record "$NAME" "$LANE_FILE"
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
