#!/bin/bash
# Live writes, two builds in turn: a server (`server-live.mjs` of ANU-131: 160 requests a second for 60 s, then as fast as
# it answers) and the library (`magpie-bench live`: 200 traces open at once, each span written twice, a commit every 2,000
# upserts) with each set. usage: live.sh "<round ...>" <set ...>; BUILDS="main new" DURS="none" SERVER=1
here="$(cd "$(dirname "$0")" && pwd)"
. "$here/../../anu131-groups/scripts/lib.sh"
read -r a b <<< "${BUILDS:-main new}"
N=$1; shift
for r in $N; do
  if [ $((r % 2)) = 1 ]; then order="$a $b"; else order="$b $a"; fi
  [ "${SERVER:-1}" = 0 ] || for build in $order; do
    quiet; node "$J/server-live.mjs" "$B/$build-server" "$W/live-$build" "$build-$r" >> "$O/server-live.jsonl" 2>> "$O/server-live.err"
  done
  for set in "$@"; do for d in ${DURS:-none}; do for build in $order; do
    s=$W/live-$r-$set-$d-$build; cat "$D/$set/spans.ndjson" > /dev/null; quiet
    /usr/bin/time -v -o "$s.time" env MAGPIE_DURABILITY=$d "$B/$build" live "$D/$set" "$s" $V > /dev/null 2> "$O/live-$build.err"; rc=$?
    node "$here/live-line.mjs" "$s" "$build-$r" "$set" "$d" $rc >> "$O/lib-live.jsonl"
    rm -rf "$s" "$s".*
  done; done; done
done
echo LIVE DONE
