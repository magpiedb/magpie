#!/usr/bin/env bash
# usage: bench/doris/run.sh <dev|small|heavy> [inverted]   env SERVER_MEM, SERVER_CPUS (bench/lane.sh; the whole container: 1 FE + 1 BE), DORIS_IMAGE, RESULTS=<dir>
# Exit 1 when a query answer is wrong or the compaction wait times out (the result file is written first for wrong answers).
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-inverted}
case "$VARIANT" in inverted) ;; *) echo "unknown variant $VARIANT" >&2; exit 1 ;; esac
case "$PROFILE" in ''|*[!A-Za-z0-9_-]*) echo "bad profile $PROFILE" >&2; exit 1 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
IMAGE=${DORIS_IMAGE:-apache/doris:all-in-one-4.1.5@sha256:7c9c0348659d3229c667246926bb8cc72d0593cef9945126c5cf8fda92fcebab}
MIB=$(lane_mib)
FE_HEAP=$((MIB / 4))m   # FE JVM heap = 1/4 of the lane; BE mem_limit = 65% (image default 40% is too small: loads failed at 3g)
export IMAGE FE_HEAP

wait_ready() { for _ in $(seq 1 240); do docker exec "$CID" mysql -h127.0.0.1 -P9030 -uroot -e 'show backends\G' 2>/dev/null | grep -q 'Alive: true' && return; sleep 1; done; echo "doris not ready" >&2; exit 1; }

# One root per store: BE storage, FE metadata, and the FE and BE log folders (fe/log/fe.log and be/log/be.INFO in the
# image: https://doris.apache.org/community/developer-guide/all-in-one-image/). run.mjs says in the snapshot whether logs were found there.
# A fresh run root (mktemp, bench/lane.sh): the store, the state files and the cidfiles are inside it. Its EXIT trap
# removes the containers of this run by the ids Docker wrote into its cidfiles, then the root, and only it.
fair_root_start "$HERE"
export LANE_FILE=$FAIR_STORE.lane.json
STORE=$FAIR_STORE
mkdir "$STORE"
mkdir -p "$STORE/be" "$STORE/fe" "$STORE/be-log" "$STORE/fe-log"
CID=$(docker run -d --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" -p 19030:9030 -p 18040:8040 \
  -e FE_HEAP="$FE_HEAP" -e BE_CONFIG_EXTRA="mem_limit = 65%" \
  -v "$STORE/be:/opt/apache-doris/be/storage" -v "$STORE/fe:/opt/apache-doris/fe/doris-meta" \
  -v "$STORE/be-log:/opt/apache-doris/be/log" -v "$STORE/fe-log:/opt/apache-doris/fe/log" "$IMAGE")
lane_record "$CID" "$LANE_FILE"
wait_ready

node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
fair_rest "$HERE" "$CID"   # the disk at rest: the container stopped gracefully, measured, started again (fresh server for the queries)
wait_ready
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"
