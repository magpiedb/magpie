#!/bin/bash
# bash count.sh <store> <score name> <user> [case ...]: instructions of one call by valgrind, for each way.
# T=<the test binary of crates/core/tests/score_joins.rs> (cargo test --release -p magpiedb --test score_joins --no-run)
set -euo pipefail
store=$1 score=$2 user=$3; shift 3
ir() { STORE=$store SCORE=$score USER=$user CASE=$1 WAY=$2 N=$3 valgrind --tool=callgrind --callgrind-out-file=/dev/null "$T" --ignored --nocapture count 2>&1; }
collected() { sed -n 's/.*Collected : \([0-9]*\).*/\1/p' <<<"$1"; }
for case in "${@:-one-trace one-user one-user-rare plain all-low all sum-user sum-by-name}"; do for c in $case; do for way in before all few product; do
  a=$(ir "$c" "$way" 0) b=$(ir "$c" "$way" 2)
  echo "$(basename "$store") $c $way: $(( ($(collected "$b") - $(collected "$a")) / 2 )) instructions; $(grep -o 'answer.*\]' <<<"$b")"
done; done; done
