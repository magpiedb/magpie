#!/usr/bin/env bash
# usage: bench/quickwit/run.sh <profile> [variant]   (variant: default)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-default}
[ "$VARIANT" = default ] || { echo "unknown variant $VARIANT" >&2; exit 1; }
DIR=$(cd "$(dirname "$0")" && pwd); ROOT=$(cd "$DIR/../.." && pwd)
IMG=quickwit/quickwit:v0.9.3; NAME=tracestore-quickwit; DATA=$DIR/.data
now() { node -p 'Date.now()'; }
start_server() {
  docker run -d --name $NAME -p 127.0.0.1:7280:7280 -v "$DATA":/quickwit/qwdata $IMG run >/dev/null
  until curl -sf 127.0.0.1:7280/health/readyz >/dev/null; do sleep 0.2; done
}
stop_server() { docker rm -f $NAME >/dev/null 2>&1 || true; }

# 0. empty store, create the index (needs a running node), stop it.
stop_server; rm -rf "$DATA"; mkdir -p "$DATA"
start_server
curl -sf -XPOST 127.0.0.1:7280/api/v1/indexes -H 'content-type: application/yaml' --data-binary @"$DIR/index.yaml" >/dev/null
stop_server

# 1. ingest: `quickwit tool local-ingest` = the bulk-file loader. It exits only after every split is built and published.
T0=$(now)
docker run --rm --name $NAME-ingest -v "$DATA":/quickwit/qwdata -v "$ROOT/data/$PROFILE":/in:ro $IMG \
  tool local-ingest --index spans --input-path /in/spans.ndjson -y --no-color 2>&1 | grep -E 'Num docs|Indexed|rror' || true
T1=$(now)
DISK=$(( $(du -sk "$DATA/indexes/spans" | cut -f1) * 1024 ))
SPLITS=$(ls "$DATA/indexes/spans" | grep -c '\.split$')

# 2. query in a new server process; wait until every span is searchable.
start_server
WANT=$(node -p "require('$ROOT/data/$PROFILE/truth.json').spans")
until [ "$(curl -s -XPOST 127.0.0.1:7280/api/v1/spans/search -H 'content-type: application/json' -d '{"query":"*","max_hits":0}' | node -p 'JSON.parse(require("fs").readFileSync(0)).num_hits' 2>/dev/null)" = "$WANT" ]; do sleep 0.2; done
T2=$(now)

INGEST=$(mktemp); trap 'rm -f "$INGEST"; stop_server' EXIT
node -e '
const [t0,t1,t2,disk,splits]=process.argv.slice(1).map(Number);
console.log(JSON.stringify({ ingest_seconds:(t1-t0)/1000, server_ready_seconds:(t2-t1)/1000, disk_bytes:disk, splits,
 settings:"Quickwit 0.9.3 docker image, default node config (file metastore + local file storage). Index config bench/quickwit/index.yaml: mode strict; input/output default tokenizer with record:position (phrase queries); ids/userId/spanType/model raw tokenizer, fast where filtered/aggregated; startedAt datetime timestamp_field, fast, ms precision; inputTokens/outputTokens u64 fast; index_field_presence:true (non-default, for error:* = IS NOT NULL in Q7). Default indexing_settings and merge policy. Ingest via `quickwit tool local-ingest` (single process bulk file load, no 10MiB ingest-API request limit); ingest_seconds = that process wall time incl. docker start (ends after splits published). server_ready_seconds = new server start until all spans searchable, not in ingest_seconds. disk_bytes = du of qwdata/indexes/spans (splits + metastore.json)." }))
' "$T0" "$T1" "$T2" "$DISK" "$SPLITS" > "$INGEST"
cat "$INGEST"
node "$DIR/query.mjs" "$PROFILE" "$VARIANT" "$INGEST"
