#!/bin/bash
# Is a slower query of the new store the work of the groups, or of the place where the blocks and segments happen to lie?
# Q4 over 1,000 traces (not the 20 of truth.json) and Q1 to Q8 with 200 runs each, in turn, 3 times, on four stores: main;
# the new build right after the load and after its merges; and the store of main after the same merges.
# usage: JOIN_ANY=<binary whose open joins the segments of any store: commit 7a456922> traces.sh <set ...>
. "$(dirname "$0")/lib.sh"
export QUERY=0 KEEP=1 O2=$O O=$O/traces; mkdir -p "$O"
ask_all() { # <set> <which store> <store> <run>
  quiet
  local t; t=$("$B/groups" traces "$3" $V 1000)
  MAGPIE_BENCH_RUNS=200 "$B/groups" query "$D/$1" "$3" $V "$1" "$W/tr.q.json" > /dev/null 2>&1
  node - "$1" "$2" "$4" "$t" "$W/tr.q.json" <<'J' | tee -a "$O2/traces.jsonl"
const [,, set, store, run, t, f] = process.argv, q = JSON.parse(require('fs').readFileSync(f, 'utf8')).queries
const at = (xs) => { const s = [...xs].sort((a, b) => a - b); return +s[s.length >> 1].toFixed(5) }
const ks = Object.keys(q).filter((k) => /^Q[1-8]$/.test(k))
console.log(JSON.stringify({ set, store, run: +run, ok: ks.filter((k) => q[k].ok === true || q[k].status === 'ok').length, traces: JSON.parse(t), p50_ms: Object.fromEntries(ks.map((k) => [k, at(q[k].warm_ms)])) }))
J
}
for set in "$@"; do
  rm -rf "$W"/tr-main* "$W"/tr-new* "$W"/tr-joined*
  one tr-main main2 "$set" none > /dev/null; one tr-new groups "$set" none > /dev/null
  ask_all "$set" "new, right after the load" "$W/tr-new" 1
  cp -r "$W/tr-main" "$W/tr-joined"
  cp "$W/tr-main.ingest.json" "$W/tr-joined.ingest.json"
  "$B/groups" merge "$W/tr-new" $V; "$B/$JOIN_ANY" merge "$W/tr-joined" $V
  for r in 1 2 3; do
    ask_all "$set" "main" "$W/tr-main" $r
    ask_all "$set" "new, after the merges" "$W/tr-new" $r
    ask_all "$set" "main, after the same merges" "$W/tr-joined" $r
  done
  rm -rf "$W"/tr-main* "$W"/tr-new* "$W"/tr-joined*
done
echo TRACES DONE
