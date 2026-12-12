#!/bin/bash
# `magpie-server import` of main and of the new build: into an empty store, the same file again (a second load into a full
# store: every span replaces a stored one), and one half of the lines after the other half (most spans join a stored trace).
# The exports must be the same, line by line. usage: import.sh <set>; needs $B/main2-server (main, f86b899b) and $B/groups-server.
. "$(dirname "$0")/lib.sh"
SET=$1 I=$W/import; mkdir -p "$I"
PORT=43190
export_of() { # <store> <file>: POST /v1/export
  "$B/groups-server" --dir "$1" --http-addr 127.0.0.1:$PORT --grpc-addr 127.0.0.1:$((PORT + 1)) --durability none > /dev/null 2>&1 & local pid=$!
  until curl -sf "http://127.0.0.1:$PORT/healthz" > /dev/null; do sleep 0.2; done
  curl -sN "http://127.0.0.1:$PORT/v1/export" -d '{}' > "$2"; kill $pid; wait $pid 2> /dev/null
}
run() { # <label> <binary> <store> <file> [flags]
  local label=$1 bin=$2 s=$3 f=$4; shift 4
  cat "$f" > /dev/null; quiet
  memory_of "^$B/$bin import" "$O/$label.mem"
  /usr/bin/time -v -o "$O/$label.time" "$B/$bin" import --dir "$s" --format magpie "$@" "$f" > "$O/$label.json" 2> /dev/null; local rc=$?
  wait $SAMPLER
  python3 - "$label" "$bin" "$SET" "$rc" "$O/$label" "$s" "$*" <<'P' | tee -a "$O/import.jsonl"
import json, os, re, sys
label, bin, set_, rc, o, store, flags = sys.argv[1:8]
r = json.load(open(o + ".json")); t = open(o + ".time").read(); m = [int(x) for x in open(o + ".mem").read().split()]
size = sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(store) for f in fs)
wall = re.search(r"Elapsed.*: ([\d:.]+)", t).group(1).split(":"); wall = sum(float(x) * 60 ** i for i, x in enumerate(reversed(wall)))
print(json.dumps({"label": label, "bin": bin, "set": set_, "flags": flags, "rc": int(rc), "wall_s": round(wall, 2), "import_s": r["seconds"], "spans": r["spans"], "in_store": r["spansInStore"], "commits": r["commits"], "runs": r["runs"],
                  "peak_anon_bytes": m[0] if m else None, "peak_rss_kb": int(re.search(r"Maximum resident.*: (\d+)", t).group(1)), "user_s": float(re.search(r"User time.*: ([\d.]+)", t).group(1)), "store_bytes": size}))
P
}
digest() { python3 - "$1" <<'P'
import hashlib, sys
n, h = 0, 0
for line in open(sys.argv[1], "rb"):   # the sum of the hashes of the lines: their order does not matter
    n += 1; h = (h + int.from_bytes(hashlib.sha256(line).digest()[:16], "big")) % 2**128
print(f"{n} {h:032x}")
P
}
[ -e "$I/$SET.ndjson" ] || { "$B/groups" ingest "$D/$SET" "$I/src" $V > /dev/null 2>&1; export_of "$I/src" "$I/$SET.ndjson"; rm -rf "$I/src" "$I"/src.*.json
  awk -v a="$I/$SET.odd" -v b="$I/$SET.even" 'NR % 2 {print > a; next} {print > b}' "$I/$SET.ndjson"; }
echo "{\"digest\": \"the export itself\", \"set\": \"$SET\", \"lines_and_hash\": \"$(digest "$I/$SET.ndjson")\"}" >> "$O/import.jsonl"
for r in 1 2 3; do
  for k in "main main2-server --memory-mb 1024" "groups groups-server" "groups1024 groups-server --memory-mb 1024" "groups256 groups-server --memory-mb 256" "main256 main2-server --memory-mb 256"; do
    set -- $k; n=$1 bin=$2; shift 2
    case $n in *256) [ $r = 1 ] || continue ;; esac   # once, for the table of the docs
    run "import$r-$SET-$n-empty" $bin "$I/$n" "$I/$SET.ndjson" "$@"
    if [ $r = 1 ]; then
      run "import$r-$SET-$n-again" $bin "$I/$n" "$I/$SET.ndjson" "$@"
      export_of "$I/$n" "$I/$n.out"; echo "{\"digest\": \"$n: the same file two times\", \"set\": \"$SET\", \"lines_and_hash\": \"$(digest "$I/$n.out")\"}" >> "$O/import.jsonl"; rm -rf "$I/$n"
      run "import$r-$SET-$n-half1" $bin "$I/$n" "$I/$SET.odd" "$@"; run "import$r-$SET-$n-half2" $bin "$I/$n" "$I/$SET.even" "$@"
      export_of "$I/$n" "$I/$n.out"; echo "{\"digest\": \"$n: one half, then the other\", \"set\": \"$SET\", \"lines_and_hash\": \"$(digest "$I/$n.out")\"}" >> "$O/import.jsonl"
    fi
    rm -rf "$I/$n" "$I/$n.out"
  done
done
tail -n 40 "$O/import.jsonl" | cut -c1-400
rm -f "$I/$SET.ndjson" "$I/$SET.odd" "$I/$SET.even"
echo IMPORT DONE
