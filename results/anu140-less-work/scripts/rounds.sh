#!/bin/bash
# The timed rounds of ANU-140: two builds in turn (B=<folder of the programs>, names in BUILDS), the first one first in odd
# rounds. Each load, then disk and Q1 to Q8 (8 runs each), then the merges that `close` does not wait for, and disk and Q1
# to Q8 again. The helpers are those of ANU-131 (`lib.sh`: `one`, `quiet`).
# usage: rounds.sh "<round ...>" <set ...>; BUILDS="main new" DURS="none disk" QUERY_RUNS=8
. "$(dirname "$0")/../../anu131-groups/scripts/lib.sh"
export QUERY_RUNS=${QUERY_RUNS:-8} MERGE=1
read -r a b <<< "${BUILDS:-main new}"
N=$1; shift
for r in $N; do
  if [ $((r % 2)) = 1 ]; then order="$a $b"; else order="$b $a"; fi
  for set in "$@"; do
    # The full history has no truth.json: its answers are not checked here (the same texts are in `real-swe-smith`).
    q=1; [ -f "$D/$set/truth.json" ] || q=0
    for d in ${DURS:-none}; do
      for build in $order; do QUERY=$q one "r$r-$set-$d-$build" "$build" "$set" "$d"; done
    done
  done
done
echo ROUNDS DONE
