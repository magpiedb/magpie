#!/bin/zsh
# Gate 4c (F-4c): the measure of F77's kinds, gate 4's code (before) and gate 4c's (after), back to back on each data
# set, the same stores (pieces on and off, loaded by magpie-bench zstd9-b1048576), the same queries (SEARCH_SEED=1).
# The binaries are crates/core/tests/real_search.rs built at 3dc98f1 (before) and at the gate 4c commit (after).
# Rough clocks of a BUSY machine (other sessions, the planted-bug campaign): a direction only, never a timed result.
# Usage: [WAYS="before after"] search.sh <tmp dir with real-search-<way> for each way, index/<set>-on|off> <set> ...
# Part 2 (D302): WAYS="part1 d302": real-search-part1 is the binary "after" of part 1 (the engine of c3e9281), and
# real-search-d302 the binary of the D302 commit; files search-part1-<set>.json and search-d302-<set>.json.
set -u
T=$1; shift
OUT=$(cd "$(dirname "$0")" && pwd)
for P in "$@"; do
  for W in ${=WAYS:-before after}; do
    echo "$(date +%T) START $W $P load $(uptime | sed 's/.*averages: //')"
    SEARCH_ON=$T/index/$P-on SEARCH_OFF=$T/index/$P-off SEARCH_OUT=$OUT/search-$W-$P.json SEARCH_N=12 \
      nice -n 15 "$T/real-search-$W" search --ignored --exact --nocapture > "$T/$W-$P-search.txt" 2>&1
    rc=$?
    echo "$(date +%T) $W $P rc=$rc"
  done
done
echo SEARCH DONE
