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
IMAGE=${ELASTICSEARCH_IMAGE:-docker.elastic.co/elasticsearch/elasticsearch:9.5.7@sha256:8aa3b18f6a26880f4c2fa1ffb37a48213e201b0b6a1a47412c66b1f5d533de91}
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
# A fresh run root (mktemp, bench/lane.sh): the store, the state files and the cidfiles are inside it. Its EXIT trap
# removes the containers of this run by the ids Docker wrote into its cidfiles, then the root, and only it.
fair_root_start "$HERE"
export LANE_FILE=$FAIR_STORE.lane.json
STORE=$FAIR_STORE
mkdir "$STORE"
mkdir -p "$STORE/data" "$STORE/logs"; chmod 777 "$STORE/data" "$STORE/logs"
CID=$(docker run -d --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" -p 127.0.0.1:19200:9200 \
  -e discovery.type=single-node -e xpack.security.enabled=false -e "ES_JAVA_OPTS=-Xms$HEAP -Xmx$HEAP" \
  -e cluster.routing.allocation.disk.threshold_enabled=false \
  -v "$STORE/data:/usr/share/elasticsearch/data" -v "$STORE/logs:/usr/share/elasticsearch/logs" "$IMAGE")
lane_record "$CID" "$LANE_FILE"
wait_ready
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
fair_rest "$HERE" "$CID"   # the disk at rest: the container stopped gracefully, measured, started again (fresh server for the queries)
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
