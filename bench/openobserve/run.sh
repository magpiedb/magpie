#!/usr/bin/env bash
# usage: bench/openobserve/run.sh <dev|small|heavy> [fts]
#   env: OPENOBSERVE_IMAGE (default the pin below), SERVER_MEM / SERVER_CPUS (the server lane, bench/lane.sh), RESULTS=<dir>
# Exit 1 when a query answer is wrong (the result file is written first) or the load never settles.
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts}
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${OPENOBSERVE_IMAGE:-public.ecr.aws/zinclabs/openobserve:v1.2.0@sha256:896361d533cac56ef346d940b1ddd6664e04d5f9606bd80b4a2e28069a33020e}
# One store per variant (bench/fair-disk.mjs variantPaths) = ZO_DATA_DIR (wal/, stream/, db/, cache/, tmp/, mmdb/ below it by
# default). State file and lane record are siblings, outside it. The server logs to stdout (ZO_LOG_FILE_DIR empty).
export IMAGE

wait_ready() { for _ in $(seq 1 240); do curl -sf http://localhost:15080/healthz >/dev/null && return; sleep 0.5; done; echo "openobserve not ready" >&2; exit 1; }

# Empty store for every ingest.
# A fresh run root (mktemp, bench/lane.sh): the store, the state files and the cidfiles are inside it. Its EXIT trap
# removes the containers of this run by the ids Docker wrote into its cidfiles, then the root, and only it.
fair_root_start "$HERE"
export LANE_FILE=$FAIR_STORE.lane.json
STORE=$FAIR_STORE
mkdir "$STORE"
# ZO_INGEST_ALLOWED_UPTO/IN_FUTURE (hours): default accepts only the last 5h / next 24h; spans are Oct-Nov 2026, so allow ~11 years.
# ZO_MAX_FILE_RETENTION_TIME (s): default 600 keeps rows in WAL up to 10 min before parquet+index; 10 makes the flush wait short.
#   Kept as before ANU-70; a run with the default is a named variant for later.
# Env names and defaults checked in src/config/src/config.rs at tag v1.2.0 (https://raw.githubusercontent.com/openobserve/openobserve/v1.2.0/src/config/src/config.rs):
# ZO_WAL_FSYNC_DISABLED default true (no fsync); false = sync_data of the WAL file on every write, before the ingest answers (disk-synced tier).
# ZO_RESULT_CACHE_ENABLED default true; false = no saved answers.
# ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED default false in v1.2.0 ("Toggle tantivy result cache"); set so the file says it. Its size limit is
#   not used to turn it off: a 0 there is replaced by a default.
# ZO_FEATURE_QUERY_STREAMING_AGGS default true (the aggregation cache of streamed requests); false, so no request shape can use it.
CID=$(docker run -d --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" -p 15080:5080 -v "$STORE:/data" \
  -e ZO_DATA_DIR=/data -e ZO_ROOT_USER_EMAIL=bench@example.com -e ZO_ROOT_USER_PASSWORD='Bench#Pass123' \
  -e ZO_INGEST_ALLOWED_UPTO=100000 -e ZO_INGEST_ALLOWED_IN_FUTURE=100000 -e ZO_MAX_FILE_RETENTION_TIME=10 -e ZO_RESULT_CACHE_ENABLED=false \
  -e ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false -e ZO_FEATURE_QUERY_STREAMING_AGGS=false -e ZO_WAL_FSYNC_DISABLED=false \
  "$IMAGE")
lane_record "$CID" "$LANE_FILE"
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
fair_rest "$HERE" "$CID"   # the disk at rest: the container stopped gracefully, measured, started again (fresh server for the queries)
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
