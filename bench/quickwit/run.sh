#!/usr/bin/env bash
# usage: bench/quickwit/run.sh <profile> [variant]   (variant: default)
# exit 1 when the load fails or an answer is wrong (after the result file is written)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-default}
[ "$VARIANT" = default ] || { echo "unknown variant $VARIANT" >&2; exit 1; }
DIR=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$DIR/../.." && pwd)
IMG=quickwit/quickwit:v0.9.3; NAME=tracestore-quickwit; DATA=$DIR/.data
# Every quickwit process (server and local-ingest) reads bench/quickwit/node.yaml: partial request cache off.
CONF=(-e QW_CONFIG=/quickwit/config/bench.yaml -v "$DIR/node.yaml":/quickwit/config/bench.yaml:ro)
now() { node -p 'Date.now()'; }
start_server() {
  docker run -d --name $NAME -p 127.0.0.1:7280:7280 "${CONF[@]}" -v "$DATA":/quickwit/qwdata $IMG run >/dev/null
  for _ in $(seq 1 600); do curl -sf 127.0.0.1:7280/health/readyz >/dev/null && return; sleep 0.2; done
  echo "quickwit not ready" >&2; exit 1
}
stop_server() { docker rm -f $NAME >/dev/null 2>&1 || true; }
INGEST=$(mktemp); LOG=$(mktemp); trap 'rm -f "$INGEST" "$LOG"; stop_server' EXIT

# 0. empty store, create the index (needs a running node), stop it. A fresh container each time.
stop_server; rm -rf "$DATA"; mkdir -p "$DATA"
start_server
curl -sf -XPOST 127.0.0.1:7280/api/v1/indexes -H 'content-type: application/yaml' --data-binary @"$DIR/index.yaml" >/dev/null
stop_server

# 1. ingest: `quickwit tool local-ingest` = the bulk-file loader. It exits only after every split is built and published,
# and exits non-zero when a document is invalid ("failed to ingest all the documents", quickwit-cli/src/tool.rs at v0.9.3).
# The status is the loader's own (no pipe): a failed load stops the script.
T0=$(now)
docker run --rm --name $NAME-ingest "${CONF[@]}" -v "$DATA":/quickwit/qwdata -v "$ROOT/data/$PROFILE":/in:ro $IMG \
  tool local-ingest --index spans --input-path /in/spans.ndjson -y --no-color > "$LOG" 2>&1 \
  || { echo "local-ingest failed:" >&2; tail -20 "$LOG" >&2; exit 1; }
T1=$(now)
grep -E 'Indexed|Num docs|rror' "$LOG" || true   # display only; the count is checked below
WANT=$(node -p "require('$ROOT/data/$PROFILE/truth.json').spans")
# "Indexed N documents in ..." (tool.rs): N must be the span count, with no "out of" (= invalid documents).
INDEXED=$(sed -nE 's/^Indexed ([0-9,]+) documents in .*/\1/p' "$LOG" | tr -d ,)
[ "$INDEXED" = "$WANT" ] || { echo "local-ingest indexed '${INDEXED}' documents, truth says $WANT" >&2; tail -20 "$LOG" >&2; exit 1; }
DISK=$(( $(du -sk "$DATA/indexes/spans" | cut -f1) * 1024 ))
SPLITS=$(ls "$DATA/indexes/spans" | grep -c '\.split$')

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

node -e '
const [t0,t1,t2,disk,splits]=process.argv.slice(1).map(Number);
console.log(JSON.stringify({ ingest_seconds:(t1-t0)/1000, server_ready_seconds:(t2-t1)/1000, disk_bytes:disk, splits,
 settings:"Quickwit 0.9.3 docker image, fresh container per run, no --memory limit (as before). Node config bench/quickwit/node.yaml: searcher.partial_request_cache_capacity=0 (answer cache off, node-config.md v0.9.3), all else default (file metastore + local file storage). Index config bench/quickwit/index.yaml: mode strict; input/output default tokenizer with record:position (phrase queries); ids/userId/spanType/model raw tokenizer, fast where filtered/aggregated; startedAt datetime timestamp_field, fast, ms precision; inputTokens/outputTokens u64 fast; index_field_presence:true (non-default, for error:* = IS NOT NULL in Q7). Default indexing_settings and merge policy. Ingest via `quickwit tool local-ingest` (single process bulk file load, no 10MiB ingest-API request limit); its exit status is kept and its \"Indexed N documents\" must equal the span count; ingest_seconds = that process wall time incl. docker start (ends after splits published). server_ready_seconds = new server start until all spans searchable, not in ingest_seconds. disk_bytes = du of qwdata/indexes/spans (splits + metastore.json), as before." }))
' "$T0" "$T1" "$T2" "$DISK" "$SPLITS" > "$INGEST"
cat "$INGEST"
node "$DIR/query.mjs" "$PROFILE" "$VARIANT" "$INGEST"   # its exit status (1 = a wrong answer) is the script's
