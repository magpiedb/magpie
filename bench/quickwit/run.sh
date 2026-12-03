#!/usr/bin/env bash
# usage: bench/quickwit/run.sh <profile> [variant]   (variant: default)
#   env: QUICKWIT_IMAGE (default the pin below), SERVER_MEM / SERVER_CPUS (the server lane, bench/lane.sh)
# exit 1 when the load fails or an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-default}
[ "$VARIANT" = default ] || { echo "unknown variant $VARIANT" >&2; exit 1; }
DIR=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$DIR/../.." && pwd)
. "$DIR/../lane.sh"
IMAGE=${QUICKWIT_IMAGE:-quickwit/quickwit:v0.9.3}
NAME=$(lane_name quickwit); INGEST_NAME=$(lane_name quickwit-ingest)   # the run id is in the names: two runs never share one
# The store = the data_dir /quickwit/qwdata (bench/fair-store.mjs acquires it below). State file and lane record are
# siblings, outside it. Quickwit logs to stdout (docker logs), not into the data_dir.
export IMAGE
# Every quickwit process (server and local-ingest) reads bench/quickwit/node.yaml: partial request and predicate caches off.
CONF=(-e QW_CONFIG=/quickwit/config/bench.yaml -v "$DIR/node.yaml":/quickwit/config/bench.yaml:ro)
now() { node -p 'Date.now()'; }
CID=
start_server() {
  lane_free_name "$NAME"
  CID=$(docker run -d --name "$NAME" "${LANE_ARGS[@]}" -p 127.0.0.1:7280:7280 "${CONF[@]}" -v "$STORE":/quickwit/qwdata "$IMAGE" run)
  for _ in $(seq 1 600); do curl -sf 127.0.0.1:7280/health/readyz >/dev/null && return; sleep 0.2; done
  echo "quickwit not ready" >&2; exit 1
}
stop_server() { docker rm -f "$CID" >/dev/null; } # by id: the container this script started
LOG=$(mktemp)
on_exit() { local rc=$?; rm -f "$LOG"; ( exit "$rc" ); lane_trap; } # lane_trap reads the harness's status: keep it

# Ownership first, before any file or container changes (review B1, B2): the names must be free or of this run, and the
# store's owner record is checked (bench/fair-store.mjs: a store of another live run is refused, exit 3, not touched).
lane_free_name "$NAME"
lane_free_name "$INGEST_NAME"
STORE=$(FAIR_STORE_PID=$$ node "$DIR/../fair-store.mjs" acquire "$DIR" "$PROFILE" "$VARIANT") || { rc=$?; rm -f "$LOG"; exit $rc; }
export FAIR_STORE=$STORE LANE_FILE=$STORE.lane.json
trap on_exit EXIT

# 0. create the index in the empty store (needs a running node), stop it. A fresh container each time, each in the lane.
start_server
lane_record "$NAME" "$LANE_FILE"
curl -sf -XPOST 127.0.0.1:7280/api/v1/indexes -H 'content-type: application/yaml' --data-binary @"$DIR/index.yaml" >/dev/null
stop_server

# 1. ingest: `quickwit tool local-ingest` = the bulk-file loader. It exits only after every split is built and published,
# and exits non-zero when a document is invalid ("failed to ingest all the documents", quickwit-cli/src/tool.rs at v0.9.3).
# The status is the loader's own (no pipe): a failed load stops the script.
T0=$(now)
lane_free_name "$INGEST_NAME"
docker run --rm --name "$INGEST_NAME" "${LANE_ARGS[@]}" "${CONF[@]}" -v "$STORE":/quickwit/qwdata -v "$ROOT/data/$PROFILE":/in:ro "$IMAGE" \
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

# 2. query in a new server process; wait until every span is searchable (at most 120 s, then fail: no endless wait).
start_server
GOT=
for _ in $(seq 1 600); do
  GOT=$(curl -s -XPOST 127.0.0.1:7280/api/v1/spans/search -H 'content-type: application/json' -d '{"query":"*","max_hits":0}' | node -p 'JSON.parse(require("fs").readFileSync(0)).num_hits' 2>/dev/null || true)
  [ "$GOT" = "$WANT" ] && break
  sleep 0.2
done
[ "$GOT" = "$WANT" ] || { echo "searchable spans: '$GOT', truth says $WANT" >&2; exit 1; }
T2=$(now)

# 3. the state file and the disk inventory after the load (server open, before any query), then the queries.
node "$DIR/query.mjs" load "$PROFILE" "$VARIANT" "$T0" "$T1" "$T2" "$DISK" "$SPLITS"
node "$DIR/query.mjs" query "$PROFILE" "$VARIANT"   # its exit status (1 = a wrong answer) is the script's
