#!/usr/bin/env bash
# The pages of span ids, two builds on one store. About a minute for each.
#   run.sh count|time <old binary> <new binary> [spans of the store, default 800000]
# The binaries are the example `ids` built in a checkout of each version:
#   mkdir -p crates/core/examples && cp results/cost-2026-12-26/trace-ids/ids.rs crates/core/examples/ && cargo build --release -p magpiedb --example ids
# count: instructions of one call (callgrind, one thread). time: the best and the middle of 100 calls, old and new in turns.
# It stops if the two builds do not give the same answer (a hash of the whole page).
set -euo pipefail
what=$1 old=$(realpath "$2") new=$(realpath "$3") spans=${4:-800000}
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
"$old" make "$work/store" "$spans"
uptime
for case in {tree-9,tree-50,tree-2000,search-9-in-trace,search-50-in-trace,search-1000-in-trace}{,-middle} search-9 search-50 search-1000 traces-50; do
  answers=()
  for round in 1 2; do for build in old new; do
    if [ "$what" = count ]; then
      [ $round = 1 ] || continue
      valgrind --tool=callgrind --callgrind-out-file=/dev/null --collect-atstart=no --toggle-collect=measured "${!build}" "$case" "$work/store" 1 >"$work/out" 2>"$work/err"
      line="$(cut -d' ' -f1-3 "$work/out") instructions $(sed -n 's/.*Collected : //p' "$work/err")"
    else
      line=$("${!build}" "$case" "$work/store" 100)
    fi
    echo "$build $line"
    answers+=("$(cut -d' ' -f3 <<<"$line")")
  done; done
  [ "$(printf '%s\n' "${answers[@]}" | sort -u | wc -l)" = 1 ] || { echo "WRONG: other answers for $case" >&2; exit 1; }
done
uptime
