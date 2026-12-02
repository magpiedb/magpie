#!/usr/bin/env bash
# usage: bench/doris/run.sh <dev|small|heavy> [inverted]   env MEM=4g (whole container: 1 FE + 1 BE), RESULTS=<dir>
# Exit 1 when a query answer is wrong or the compaction wait times out (the result file is written first for wrong answers).
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-inverted}
HERE=$(cd "$(dirname "$0")" && pwd)
IMAGE=apache/doris:all-in-one-4.1.5
NAME=tracestore-doris
MEM=${MEM:-4g}
FE_HEAP=$(( ${MEM%g} * 1024 / 4 ))m   # FE JVM heap = 1/4 of the container; BE gets 65% (image default is 40%, too small: loads fail at 3g)
rm -rf "$HERE/.data"; mkdir -p "$HERE/.data/be" "$HERE/.data/fe"   # empty store for every ingest

trap 'docker stop "$NAME" >/dev/null 2>&1 || true' EXIT
wait_ready() { for _ in $(seq 1 240); do docker exec "$NAME" mysql -h127.0.0.1 -P9030 -uroot -e 'show backends\G' 2>/dev/null | grep -q 'Alive: true' && return; sleep 1; done; echo "doris not ready" >&2; exit 1; }

docker rm -f "$NAME" >/dev/null 2>&1 || true   # always a new container, so --memory is the one asked for
docker run -d --name "$NAME" --memory "$MEM" -p 19030:9030 -p 18040:8040 \
    -e FE_HEAP="$FE_HEAP" -e BE_CONFIG_EXTRA="mem_limit = 65%" \
    -v "$HERE/.data/be:/opt/apache-doris/be/storage" -v "$HERE/.data/fe:/opt/apache-doris/fe/doris-meta" "$IMAGE" >/dev/null
wait_ready

MEM=$MEM FE_HEAP=$FE_HEAP IMAGE=$IMAGE node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
docker restart "$NAME" >/dev/null   # queries start on a fresh server process
wait_ready
MEM=$MEM FE_HEAP=$FE_HEAP IMAGE=$IMAGE node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
