#!/usr/bin/env bash
# usage: bench/postgres/run.sh <dev|small|heavy> [gin|gin-stored]   exit 1 when an answer is wrong (after the result file is written)
# env: SERVER_MEM, SERVER_CPUS (bench/lane.sh), POSTGRES_IMAGE (default postgres:18.7), RESULTS=<dir>
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-gin}
case "$VARIANT" in gin|gin-stored) ;; *) echo "unknown variant $VARIANT" >&2; exit 1 ;; esac
case "$PROFILE" in ''|*[!A-Za-z0-9_-]*) echo "bad profile $PROFILE" >&2; exit 1 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${POSTGRES_IMAGE:-postgres:18.7}
NAME=tracestore-postgres
STORE=$HERE/.data/$PROFILE-$VARIANT   # the store root; its .ingest.json and .lane.json are siblings, outside it (bench/fair-disk.mjs variantPaths)
MIB=$(lane_mib)
export IMAGE LANE_FILE=$STORE.lane.json

wait_ready() { for _ in $(seq 1 120); do docker exec "$NAME" pg_isready -q -h localhost -U postgres && return; sleep 0.5; done; echo "postgres not ready" >&2; exit 1; }

# A new container and an empty store per run: an old container keeps its old limits (docs/agents/lessons.md).
lane_free_name "$NAME"
rm -rf "$STORE" "$STORE.ingest.json" "$STORE.lane.json"; mkdir -p "$STORE"
trap 'lane_rm $?' EXIT
# The store root is /var/lib/postgresql; PGDATA is below it (run.mjs reads SHOW data_directory).
# shared_buffers = 1/4 and effective_cache_size = 3/4 of the lane (1GB / 3GB at 4g, as before); the rest unchanged.
docker run -d --name "$NAME" "${LANE_ARGS[@]}" --shm-size 1g -p 15432:5432 -e POSTGRES_PASSWORD=bench \
  -v "$STORE:/var/lib/postgresql" "$IMAGE" \
  -c shared_buffers=$((MIB / 4))MB -c work_mem=64MB -c maintenance_work_mem=1GB -c effective_cache_size=$((MIB * 3 / 4))MB -c max_wal_size=8GB >/dev/null
lane_record "$NAME" "$LANE_FILE"
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
