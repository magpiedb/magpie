#!/usr/bin/env bash
# usage: bench/openobserve/run.sh <dev|small|heavy> [fts]      env: MEM (default 4g), RESULTS=<dir>
# Exit 1 when a query answer is wrong (the result file is written first) or the load never settles.
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=public.ecr.aws/zinclabs/openobserve:v1.2.0
NAME=tracestore-openobserve
MEM=${MEM:-4g}
export MEM IMAGE
trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT

wait_ready() { for _ in $(seq 1 240); do curl -sf http://localhost:15080/healthz >/dev/null && return; sleep 0.5; done; echo "openobserve not ready" >&2; exit 1; }

# Empty store for every ingest.
docker rm -f "$NAME" >/dev/null 2>&1 || true
rm -rf "$HERE/.data"; mkdir -p "$HERE/.data"
# ZO_INGEST_ALLOWED_UPTO/IN_FUTURE (hours): default accepts only the last 5h / next 24h; spans are Oct-Nov 2026, so allow ~11 years.
# ZO_MAX_FILE_RETENTION_TIME (s): default 600 keeps rows in WAL up to 10 min before parquet+index; 10 makes the flush wait short.
# Env names and defaults checked in src/config/src/config.rs at tag v1.2.0 (https://raw.githubusercontent.com/openobserve/openobserve/v1.2.0/src/config/src/config.rs):
# ZO_WAL_FSYNC_DISABLED default true (no fsync); false = sync_data of the WAL file on every write, before the ingest answers (disk-synced tier).
# ZO_RESULT_CACHE_ENABLED default true; false = no saved answers.
# ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED default false in v1.2.0 ("Toggle tantivy result cache"); set so the file says it. Its size limit is
#   not used to turn it off: a 0 there is replaced by a default.
docker run -d --name "$NAME" --memory "$MEM" -p 15080:5080 -v "$HERE/.data:/data" \
  -e ZO_DATA_DIR=/data -e ZO_ROOT_USER_EMAIL=bench@example.com -e ZO_ROOT_USER_PASSWORD='Bench#Pass123' \
  -e ZO_INGEST_ALLOWED_UPTO=100000 -e ZO_INGEST_ALLOWED_IN_FUTURE=100000 -e ZO_MAX_FILE_RETENTION_TIME=10 -e ZO_RESULT_CACHE_ENABLED=false \
  -e ZO_INVERTED_INDEX_RESULT_CACHE_ENABLED=false -e ZO_WAL_FSYNC_DISABLED=false \
  "$IMAGE" >/dev/null
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
