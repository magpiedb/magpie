#!/usr/bin/env bash
# usage: bench/quickwit/run.sh <profile> [variant]   (variant: default)
#   env: QUICKWIT_IMAGE (default the pin below), SERVER_MEM / SERVER_CPUS (the server lane, bench/lane.sh)
# exit 1 when the load fails or an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-default}
[ "$VARIANT" = default ] || { echo "unknown variant $VARIANT" >&2; exit 1; }
DIR=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$DIR/../.." && pwd)
. "$DIR/../lane.sh"
IMAGE=${QUICKWIT_IMAGE:-quickwit/quickwit:v0.9.3@sha256:7c3f5061ea7c00921205c295833f152871d057ec1a9e4c9b1d36131dacc420bd}
# The store = the data_dir /quickwit/qwdata, in the run root made below. State file and lane record are
# siblings, outside it. Quickwit logs to stdout (docker logs), not into the data_dir.
export IMAGE
# Every quickwit process (server and local-ingest) reads bench/quickwit/node.yaml: partial request and predicate caches off.
CONF=(-e QW_CONFIG=/quickwit/config/bench.yaml -v "$DIR/node.yaml":/quickwit/config/bench.yaml:ro)
now() { node -p 'Date.now()'; }
CID=
wait_ready() { for _ in $(seq 1 600); do curl -sf 127.0.0.1:7280/health/readyz >/dev/null && return; sleep 0.2; done; echo "quickwit not ready" >&2; exit 1; }
start_server() {
  CID=$(docker run -d --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" -p 127.0.0.1:7280:7280 "${CONF[@]}" -v "$STORE":/quickwit/qwdata "$IMAGE" run)
  wait_ready
}
stop_server() { docker rm -f "$CID" >/dev/null; } # by the id of its own docker run

# A fresh run root (mktemp, bench/lane.sh): the store, the state files, the loader log and the cidfiles are inside it.
# Its EXIT trap (fair_exit, the status passed in) removes the containers of this run by the ids Docker wrote into its
# cidfiles, then the root, and only it: on success and on failure alike (review RM1).
fair_root_start "$DIR"
export LANE_FILE=$FAIR_STORE.lane.json
STORE=$FAIR_STORE
mkdir "$STORE"
LOG=$FAIR_RUN_ROOT/local-ingest.log

# 0. create the index in the empty store (needs a running node), stop it. A fresh container each time, each in the lane.
start_server
curl -sf -XPOST 127.0.0.1:7280/api/v1/indexes -H 'content-type: application/yaml' --data-binary @"$DIR/index.yaml" >/dev/null
stop_server

# 1. ingest: `quickwit tool local-ingest` = the bulk-file loader. It exits only after every split is built and published,
# and exits non-zero when a document is invalid ("failed to ingest all the documents", quickwit-cli/src/tool.rs at v0.9.3).
# The status is the loader's own (no pipe): a failed load stops the script.
T0=$(now)
docker run --rm --cidfile "$(lane_cidfile)" "${LANE_ARGS[@]}" "${CONF[@]}" -v "$STORE":/quickwit/qwdata -v "$ROOT/data/$PROFILE":/in:ro "$IMAGE" \
  tool local-ingest --index spans --input-path /in/spans.ndjson -y --no-color > "$LOG" 2>&1 \
  || { echo "local-ingest failed:" >&2; tail -20 "$LOG" >&2; exit 1; }
T1=$(now)
grep -E 'Indexed|Num docs|rror' "$LOG" || true   # display only; the count is checked below
WANT=$(node -p "require('$ROOT/data/$PROFILE/truth.json').spans")
# "Indexed N documents in ..." (tool.rs): N must be the span count, with no "out of" (= invalid documents).
INDEXED=$(sed -nE 's/^Indexed ([0-9,]+) documents in .*/\1/p' "$LOG" | tr -d ,)
[ "$INDEXED" = "$WANT" ] || { echo "local-ingest indexed '${INDEXED}' documents, truth says $WANT" >&2; tail -20 "$LOG" >&2; exit 1; }
DISK=$(( $(du -sk "$STORE/indexes/spans" | cut -f1) * 1024 ))   # the legacy disk_bytes, as before
SPLITS=$(ls "$STORE/indexes/spans" | grep -c '\.split$')

# Every span searchable: a count of all spans answers the truth's count (at most 120 s, then fail: no endless wait).
# readyz is not enough: right after a start, readyz (and /api/v1/cluster) said ready while every search failed for
# 0.8 s with "no available searcher nodes in the cluster" (probe of 2026-12-05 on dev; the searcher pool fills later),
# and all 64 query runs of the dev step failed after the restart of `rest`. So this wait runs after BOTH starts.
wait_searchable() {
  GOT=
  for _ in $(seq 1 600); do
    GOT=$(curl -s -XPOST 127.0.0.1:7280/api/v1/spans/search -H 'content-type: application/json' -d '{"query":"*","max_hits":0}' | node -p 'JSON.parse(require("fs").readFileSync(0)).num_hits' 2>/dev/null || true)
    [ "$GOT" = "$WANT" ] && return 0
    sleep 0.2
  done
  echo "searchable spans: '$GOT', truth says $WANT" >&2; exit 1
}

# 2. query in a new server process; wait until every span is searchable.
start_server
lane_record "$CID" "$LANE_FILE"   # the server that is measured at rest and queried (every container of the run has the same limits)
wait_searchable
T2=$(now)

# 3. the state file with L (the published splits, read from the server), then the disk at rest: the server stopped
# gracefully, measured, started again (a fresh server for the queries), then the queries.
node "$DIR/query.mjs" load "$PROFILE" "$VARIANT" "$T0" "$T1" "$T2" "$DISK" "$SPLITS"
fair_rest "$DIR" "$CID"
wait_ready
wait_searchable   # outside every timer; what it reads is in query.mjs SETTINGS
node "$DIR/query.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
