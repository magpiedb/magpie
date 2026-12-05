#!/usr/bin/env bash
# What Quickwit answers after a start (review F2 of 926e036; bench/FAIR-RUN.md): the harness's load on dev, then 10
# restarts (docker stop -t 300 + docker start, as `rest` and fair_rest do), each followed by restart-poll.mjs: when readyz,
# the count of all spans and the pool count (start time after all data) first answer, whether a cache or leaf counter
# moved during the waits, whether a real search right after answers. Untimed: a check, not a result. One container at a
# time, each removed by its cidfile id; a fresh run root under bench/quickwit/.data (git-ignored), deleted at the end.
# Needs Docker and the pinned image. usage: bench/quickwit/restart-probe.sh > <file>   (one JSON line per start)
set -uo pipefail
B=$(cd "$(dirname "$0")" && pwd); R=$(cd "$B/../.." && pwd); P=$B
IMAGE=$(sed -nE 's/^IMAGE=\$\{QUICKWIT_IMAGE:-(.*)\}$/\1/p' $B/run.sh)
WANT=$(node -p "require('$R/data/dev/truth.json').spans")
mkdir -p "$B/.data"; W=$(mktemp -d "$B/.data/probe-XXXXXXXX"); mkdir "$W/store"
LANE=(--memory 5g --memory-swap 5g --cpus 4)
CONF=(-e QW_CONFIG=/quickwit/config/bench.yaml -v "$B/node.yaml":/quickwit/config/bench.yaml:ro)
cleanup() { for f in "$W"/cid.*; do [ -s "$f" ] && docker rm -f "$(cat "$f")" >/dev/null 2>&1; done; left=""; for f in "$W"/cid.*; do [ -s "$f" ] && left="$left$(docker ps -aq --no-trunc --filter id=$(cat "$f"))"; done; echo "containers left: [$left]"; rm -rf "$W"; }
trap cleanup EXIT
ready() { for _ in $(seq 1 600); do curl -sf 127.0.0.1:7280/health/readyz >/dev/null && return 0; sleep 0.2; done; return 1; }
CID=$(docker run -d --cidfile "$W/cid.1" "${LANE[@]}" -p 127.0.0.1:7280:7280 "${CONF[@]}" -v "$W/store":/quickwit/qwdata "$IMAGE" run); ready || exit 1
curl -sf -XPOST 127.0.0.1:7280/api/v1/indexes -H 'content-type: application/yaml' --data-binary @"$B/index.yaml" >/dev/null || exit 1
docker rm -f "$CID" >/dev/null
docker run --rm --cidfile "$W/cid.2" "${LANE[@]}" "${CONF[@]}" -v "$W/store":/quickwit/qwdata -v "$R/data/dev":/in:ro "$IMAGE" tool local-ingest --index spans --input-path /in/spans.ndjson -y --no-color > "$W/ingest.log" 2>&1 || { tail -3 "$W/ingest.log"; exit 1; }
CID=$(docker run -d --cidfile "$W/cid.3" "${LANE[@]}" -p 127.0.0.1:7280:7280 "${CONF[@]}" -v "$W/store":/quickwit/qwdata "$IMAGE" run); ready || exit 1
echo "first start: $(node $P/restart-poll.mjs http://127.0.0.1:7280 $WANT)"
for i in $(seq 1 10); do
  docker stop -t 300 "$CID" >/dev/null; ec=$(docker inspect -f '{{.State.ExitCode}}' "$CID")
  docker start "$CID" >/dev/null
  echo "restart $i (stop exit $ec): $(node $P/restart-poll.mjs http://127.0.0.1:7280 $WANT)"
done
