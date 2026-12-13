#!/bin/bash
# `magpie-server import` of a whole data set into an empty store, two builds in turn. It reads the file on several
# threads, so the one thread of the bench that parses the JSON is not the limit. The file is the export of a store; the
# export of each imported store (round 1) must hold the same lines. usage: import.sh "<round ...>" <set ...>; BUILDS="main new"
. "$(dirname "$0")/../../anu131-groups/scripts/lib.sh"
read -r a b <<< "${BUILDS:-main new}"
N=$1 I=$W/import PORT=43190; shift; mkdir -p "$I"
export_of() { # <store>: its lines, to the standard output
  "$B/$b-server" --dir "$1" --http-addr 127.0.0.1:$PORT --grpc-addr 127.0.0.1:$((PORT + 1)) --durability none > /dev/null 2>&1 & local pid=$!
  until curl -sf "http://127.0.0.1:$PORT/healthz" > /dev/null; do sleep 0.2; done
  curl -sN "http://127.0.0.1:$PORT/v1/export" -d '{}'; kill $pid; wait $pid 2> /dev/null
}
digest() { # the lines and the sum of their hashes: the order does not matter
  python3 -c 'import hashlib, sys
n = h = 0
for line in sys.stdin.buffer: n += 1; h = (h + int.from_bytes(hashlib.sha256(line).digest()[:16], "big")) % 2**128
print(n, f"{h:032x}")'
}
for set in "$@"; do
  f=$I/$set.ndjson
  "$B/$b" ingest "$D/$set" "$I/src" $V > /dev/null 2>&1; export_of "$I/src" > "$f"; rm -rf "$I/src" "$I"/src.*
  echo "{\"digest\": \"the file\", \"set\": \"$set\", \"lines_and_hash\": \"$(digest < "$f")\"}" >> "$O/import.jsonl"
  for r in $N; do
    if [ $((r % 2)) = 1 ]; then order="$a $b"; else order="$b $a"; fi
    for build in $order; do
      s=$I/$build l=$O/import$r-$set-$build; rm -rf "$s"; cat "$f" > /dev/null; quiet
      memory_of "^$B/$build-server import" "$l.mem"
      /usr/bin/time -v -o "$l.time" "$B/$build-server" import --dir "$s" --format magpie "$f" > "$l.json" 2> /dev/null; rc=$?
      wait $SAMPLER
      python3 - "$build" "$set" $r $rc "$l" <<'P' >> "$O/import.jsonl"
import json, re, sys
build, set_, r, rc, o = sys.argv[1:6]
j = json.load(open(o + ".json")); t = open(o + ".time").read(); m = [int(x) for x in open(o + ".mem").read().split()]
n = lambda what: float(re.search(what + r".*: ([\d.]+)", t).group(1))
print(json.dumps({"bin": build, "set": set_, "round": int(r), "rc": int(rc), "import_s": round(j["seconds"], 2), "cpu_s": round(n("User time") + n("System time"), 1), "spans": j["spans"], "in_store": j["spansInStore"], "peak_anon_bytes": m[0]}))
P
      [ "$r" != 1 ] || echo "{\"digest\": \"$build\", \"set\": \"$set\", \"lines_and_hash\": \"$(export_of "$s" | digest)\"}" >> "$O/import.jsonl"
      rm -rf "$s"
    done
  done
  rm -f "$f"
done
echo IMPORT DONE
