#!/usr/bin/env bash
# usage: bench/paradedb/run.sh <dev|small|heavy> [bm25]   exit 1 when a query answer is wrong (the result file is written first)
# env: SERVER_MEM, SERVER_CPUS (bench/lane.sh), PARADEDB_IMAGE (default paradedb/paradedb:0.27.1-pg18), RESULTS=<dir>
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-bm25}
case "$VARIANT" in bm25) ;; *) echo "unknown variant $VARIANT" >&2; exit 1 ;; esac
case "$PROFILE" in ''|*[!A-Za-z0-9_-]*) echo "bad profile $PROFILE" >&2; exit 1 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${PARADEDB_IMAGE:-paradedb/paradedb:0.27.1-pg18@sha256:5b4acb9de782433c2c990d2285dcc66db7bf85a1f3b2bc2025ac4660408193e3}
MIB=$(lane_mib)
export IMAGE

wait_ready() { for _ in $(seq 1 120); do docker exec "$CID" pg_isready -q -h localhost -U postgres && return; sleep 0.5; done; echo "postgres not ready" >&2; exit 1; }

# A fresh run root (mktemp, bench/lane.sh): the store, the state files and the cidfiles are inside it. Its EXIT trap
# removes the containers of this run by the ids Docker wrote into its cidfiles, then the root, and only it.
fair_root_start "$HERE"
export LANE_FILE=$FAIR_STORE.lane.json
STORE=$FAIR_STORE
mkdir "$STORE"
# The store root is /var/lib/postgresql; PGDATA is below it (run.mjs reads SHOW data_directory through bench/postgres/disk.mjs).
# fsync and synchronous_commit stay at their defaults (on): a commit is acknowledged after its WAL is flushed (https://www.postgresql.org/docs/18/runtime-config-wal.html).
# Same budgets as bench/postgres: shared_buffers = 1/4 and effective_cache_size = 3/4 of the lane (1GB / 3GB at 4g), the rest unchanged.
CID=$(docker run -d --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" --shm-size 1g -p 15433:5432 -e POSTGRES_PASSWORD=bench \
  -v "$STORE:/var/lib/postgresql" "$IMAGE" \
  -c shared_buffers=$((MIB / 4))MB -c work_mem=64MB -c maintenance_work_mem=1GB -c effective_cache_size=$((MIB * 3 / 4))MB -c max_wal_size=8GB)
lane_record "$CID" "$LANE_FILE"
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
fair_rest "$HERE" "$CID"   # the disk at rest: the container stopped gracefully, measured, started again (fresh server for the queries)
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
