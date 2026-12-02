#!/usr/bin/env bash
# usage: bench/elasticsearch/run.sh <dev|small|heavy> [variant]   env MEM=4g, RESULTS=<dir>
#   variant default:          Elasticsearch defaults for codec and norms
#   variant best_compression: index.codec=best_compression + norms off on input/output (smaller, maybe slower reads)
# Exit 1 when a query answer is wrong (the result file is written first).
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-default}
case "$VARIANT" in default|best_compression) ;; *) echo "unknown variant $VARIANT" >&2; exit 1 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=docker.elastic.co/elasticsearch/elasticsearch:9.5.7
NAME=tracestore-elasticsearch
MEM=${MEM:-4g}
HEAP=$(( ${MEM%g} * 1024 / 2 ))m   # heap = half of the container memory
export ES_IMAGE=$IMAGE ES_MEM=$MEM ES_HEAP=$HEAP

stop() { docker rm -f "$NAME" >/dev/null 2>&1 || true; }
start() {
  docker run -d --name "$NAME" --memory "$MEM" -p 127.0.0.1:19200:9200 \
    -e discovery.type=single-node -e xpack.security.enabled=false -e "ES_JAVA_OPTS=-Xms$HEAP -Xmx$HEAP" \
    -e cluster.routing.allocation.disk.threshold_enabled=false \
    -v "$HERE/.data:/usr/share/elasticsearch/data" "$IMAGE" >/dev/null
  for _ in $(seq 1 240); do
    curl -sf '127.0.0.1:19200/_cluster/health?wait_for_status=yellow&timeout=1s' >/dev/null 2>&1 && return
    sleep 0.5
  done
  echo "elasticsearch not ready" >&2; exit 1
}
trap stop EXIT

stop; rm -rf "$HERE/.data"; mkdir -p "$HERE/.data"; chmod 777 "$HERE/.data"
start
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
stop; start   # queries start on a fresh server process
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
