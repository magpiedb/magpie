#!/usr/bin/env bash
# usage: bench/elasticsearch/run.sh <dev|small|heavy> [variant]   env SERVER_MEM, SERVER_CPUS (bench/lane.sh), ELASTICSEARCH_IMAGE, RESULTS=<dir>
#   variant default:          Elasticsearch defaults for codec and norms
#   variant best_compression: index.codec=best_compression + norms off on input/output (smaller, maybe slower reads)
# Exit 1 when a query answer is wrong (the result file is written first).
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-default}
case "$VARIANT" in default|best_compression) ;; *) echo "unknown variant $VARIANT" >&2; exit 1 ;; esac
case "$PROFILE" in ''|*[!A-Za-z0-9_-]*) echo "bad profile $PROFILE" >&2; exit 1 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${ELASTICSEARCH_IMAGE:-docker.elastic.co/elasticsearch/elasticsearch:9.5.7}
NAME=$(lane_name elasticsearch)   # the run id is in the name: two runs never share one
MIB=$(lane_mib)
HEAP=$((MIB / 2))m   # heap = half of the lane memory, the rest for Lucene's OS file cache (as before)
export IMAGE HEAP

wait_ready() {
  for _ in $(seq 1 240); do
    curl -sf '127.0.0.1:19200/_cluster/health?wait_for_status=yellow&timeout=1s' >/dev/null 2>&1 && return
    sleep 0.5
  done
  echo "elasticsearch not ready" >&2; exit 1
}

# The store root holds the data path and the logs path of the image (the server log goes to the console in the Docker
# image; the GC log goes to logs/). The image runs as uid 1000: both folders must be writable for it.
# Ownership first, before any file or container changes (review B1, B2): the name must be free or of this run, and the
# store's owner record is checked (bench/fair-store.mjs: a store of another live run is refused, exit 3, not touched).
lane_free_name "$NAME"
STORE=$(FAIR_STORE_PID=$$ node "$HERE/../fair-store.mjs" acquire "$HERE" "$PROFILE" "$VARIANT") || exit $?
export FAIR_STORE=$STORE LANE_FILE=$STORE.lane.json
trap lane_trap EXIT
mkdir -p "$STORE/data" "$STORE/logs"; chmod 777 "$STORE/data" "$STORE/logs"
docker run -d --name "$NAME" "${LANE_ARGS[@]}" -p 127.0.0.1:19200:9200 \
  -e discovery.type=single-node -e xpack.security.enabled=false -e "ES_JAVA_OPTS=-Xms$HEAP -Xmx$HEAP" \
  -e cluster.routing.allocation.disk.threshold_enabled=false \
  -v "$STORE/data:/usr/share/elasticsearch/data" -v "$STORE/logs:/usr/share/elasticsearch/logs" "$IMAGE" >/dev/null
lane_record "$NAME" "$LANE_FILE"
wait_ready
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
