#!/bin/bash
# Live writes, the three builds in turn (the gate of ANU-131, point 5): the library (`magpie-bench live`: 200 traces open at
# once, each span written twice, a commit every 2,000 upserts) and a server (server-live.mjs). usage: live.sh <rounds>; BUILDS="main2 groups",
# DURS=none and SERVER=0 (only the library) take fewer.
. "$(dirname "$0")/lib.sh"
for r in $(seq 1 "$1"); do
  case $((r % 3)) in 1) order="main main2 groups" ;; 2) order="groups main main2" ;; 0) order="main2 groups main" ;; esac
  for b in $order; do
    case " ${BUILDS:-$order} " in *" $b "*) ;; *) continue ;; esac
    [ "${SERVER:-1}" = 0 ] || { quiet; node "$J/server-live.mjs" "$B/$b-server" "$W/live-$b" "$b-$r" >> "$O/server-live.jsonl" 2>> "$O/server-live.err"; }
    for d in ${DURS:-none os}; do
      s=$W/live-$r-$d-$b; cat "$D/small/spans.ndjson" > /dev/null; quiet
      /usr/bin/time -v -o "$s.time" env MAGPIE_DURABILITY=$d "$B/$b" live "$D/small" "$s" $V > /dev/null 2> "$O/live-$b.err"; rc=$?
      node - "$s" "$b-$r" $d $rc >> "$O/lib-live.jsonl" <<'J'
const fs = require('fs'); const [,, s, label, durability, rc] = process.argv
const i = JSON.parse(fs.readFileSync(s + '.ingest.json', 'utf8')), t = fs.readFileSync(s + '.time', 'utf8'), n = re => Number(t.match(re)?.[1] ?? NaN)
const pick = Object.fromEntries(Object.entries(i).filter(([, v]) => typeof v === 'number'))
console.log(JSON.stringify({ label, durability, rc: +rc, cpu_s: +(n(/User time \(seconds\): ([\d.]+)/) + n(/System time \(seconds\): ([\d.]+)/)).toFixed(1), ...pick }))
J
      rm -rf "$s" "$s".*
    done
  done
done
echo LIVE DONE
