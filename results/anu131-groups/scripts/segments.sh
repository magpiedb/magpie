#!/bin/bash
# How well the files of a store follow time after a bulk load and after imports (the table "A store that has data already" of
# the import docs), right after it and after the merges that wait: counts only, no times. The cases of bench/import/run.sh.
# usage, from the root of the repository: segments.sh <small> <out.jsonl>
set -euo pipefail
P=$1 OUT=$2 V=zstd9-b1048576
cargo build --release -p magpie-bench -p magpie-server -p magpie-scale 2>&1 | tail -n 1
BIN=${CARGO_TARGET_DIR:-target}/release
[ -e "data/$P/spans.ndjson" ] || node bench/gen.mjs "$P" "data/$P" > /dev/null
W=$(mktemp -d); trap 'rm -rf "$W"' EXIT; : > "$OUT"
look() { # <case> <store> [merge]
  local moment
  for moment in "right after" "after the merges"; do
    [ "$moment" = "right after" ] || "$BIN/magpie-bench" merge "$2" $V > /dev/null
    "$BIN/magpie-scale" segments --store "$2" --out "$W/s.json" > /dev/null
    node -e 'const s = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")); console.log(JSON.stringify({ case: process.argv[2], moment: process.argv[3], ...Object.fromEntries(["spans", "traces"].map((i) => [i, Object.fromEntries(["segments", "docs", "deleted_docs", "depth_mean", "depth_max"].map((k) => [k, s[i][k]]))])) }))' "$W/s.json" "$1" "$moment" | tee -a "$OUT"
  done
}
import() { "$BIN/magpie-server" import --dir "$1" --format magpie --no-builtin-prices "$2" 2> /dev/null | cut -c1-300; }
export_of() { # <store> <file>
  "$BIN/magpie-server" --dir "$1" --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 --durability none > "$W/server.log" 2>&1 & local pid=$! port=
  until port=$(sed -nE 's/.*http[^0-9]*127\.0\.0\.1:([0-9]+).*/\1/p' "$W/server.log" | head -n 1) && [ -n "$port" ]; do kill -0 $pid || { cat "$W/server.log"; exit 1; }; sleep 0.2; done
  curl -sfN "http://127.0.0.1:$port/v1/export" -d '{}' > "$2"; kill $pid; wait $pid || true
}
same() { # <case> <file>
  [ "$(LC_ALL=C sort "$2" | sha256sum)" = "$(LC_ALL=C sort "$W/direct.ndjson" | sha256sum)" ] && echo "{\"case\": \"$1\", \"export\": \"every line the same as that of the plain load\"}" | tee -a "$OUT"
}
"$BIN/magpie-bench" ingest "data/$P" "$W/direct" $V > /dev/null 2>&1
look "a plain load in the order of the file" "$W/direct"
export_of "$W/direct" "$W/direct.ndjson"
python3 -I - "$W" <<'E2'
import json, random, sys
w = sys.argv[1]
lines = open(w + "/direct.ndjson", "rb").readlines()
random.Random(1).shuffle(lines)
n = len(lines) // 2
for name, part in (("shuffled", lines), ("half1", lines[:n]), ("half2", lines[n:])):
    open(f"{w}/{name}.ndjson", "wb").writelines(part)
lines.sort(key=lambda l: json.loads(l)["startedAt"])
open(w + "/older.ndjson", "wb").writelines(lines[:n]); open(w + "/newer.ndjson", "wb").writelines(lines[n:])
E2
import "$W/a" "$W/shuffled.ndjson"; look "the same spans, shuffled, imported into an empty store" "$W/a"
export_of "$W/a" "$W/out"; same "imported" "$W/out"
import "$W/b" "$W/newer.ndjson"; import "$W/b" "$W/older.ndjson"; look "the newer half of the time range imported, then the older half" "$W/b"
import "$W/c" "$W/half1.ndjson"; import "$W/c" "$W/half2.ndjson"; look "one half of the lines imported, then the other half" "$W/c"
export_of "$W/c" "$W/out"; same "one half, then the other" "$W/out"
import "$W/a" "$W/shuffled.ndjson"; look "the whole file imported two times" "$W/a"
export_of "$W/a" "$W/out"; same "imported two times" "$W/out"
echo SEGMENTS DONE
