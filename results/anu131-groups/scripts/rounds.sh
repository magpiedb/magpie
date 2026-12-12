#!/bin/bash
# The timed rounds: the bench of main before D531 to D550 (dbb91eb9: `main`), of main after them (f86b899b: `main2`) and of
# the new build (`groups`) in turn, every data set, with and without the write log. After each load: disk at rest and Q1 to
# Q8 (8 runs each, as bench/SPEC.md). The new build also after the merges that `close` does not wait for.
# usage: rounds.sh "<round ...>" <set ...>; BUILDS="main2 groups" and DURS=none take fewer.
. "$(dirname "$0")/lib.sh"
export QUERY_RUNS=8
N=$1; shift
for r in $N; do
  case $((r % 3)) in 1) order="main main2 groups" ;; 2) order="groups main main2" ;; 0) order="main2 groups main" ;; esac
  for set in "$@"; do
    for d in ${DURS:-none disk}; do
      for b in $order; do
        case " ${BUILDS:-$order} " in *" $b "*) ;; *) continue ;; esac
        if [ $b = groups ]; then MERGE=1 one "r$r-$set-$d-$b" $b "$set" "$d"; else one "r$r-$set-$d-$b" $b "$set" "$d"; fi
      done
    done
  done
done
echo ROUNDS DONE
