#!/bin/bash
# The timed rounds: the bench of main and of the new build in turn, three times, every data set, with and without the write
# log. After each load: disk at rest and Q1 to Q8 (8 runs each, as bench/SPEC.md). The new build also after the merges that
# `close` does not wait for. usage: rounds.sh <rounds> <set ...>
. "$(dirname "$0")/lib.sh"
export QUERY_RUNS=8
N=$1; shift
for r in $(seq 1 "$N"); do
  for set in "$@"; do
    for d in none disk; do
      if [ $((r % 2)) = 1 ]; then one "r$r-$set-$d-main" main "$set" "$d"; MERGE=1 one "r$r-$set-$d-groups" groups "$set" "$d"
      else MERGE=1 one "r$r-$set-$d-groups" groups "$set" "$d"; one "r$r-$set-$d-main" main "$set" "$d"; fi
    done
  done
done
echo ROUNDS DONE
