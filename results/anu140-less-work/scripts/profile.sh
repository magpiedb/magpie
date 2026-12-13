#!/bin/bash
# Where the CPU time of a load goes: `perf` of one load, then the share of each kind of thread and of each function over
# 0.35%. usage: profile.sh <program in $B, built with line tables> <set> > profile/<program>-<set>.txt
. "$(dirname "$0")/../../anu131-groups/scripts/lib.sh"
b=$1 set=$2 s=$W/prof-$1-$2 f=$O/$1-$2.perf
rm -rf "$s" "$s".*; cat "$D/$set/spans.ndjson" > /dev/null; quiet
MAGPIE_DURABILITY=none perf record -q -F 199 -o "$f" "$B/$b" ingest "$D/$set" "$s" $V > /dev/null 2>&1
rm -rf "$s" "$s".*
echo "# $b, $set: percent of the CPU time, kind of thread, function"
perf report -i "$f" --stdio --sort comm,sym -t '|' 2> /dev/null | grep -v '^#' | grep -v '^$' |
  sed -E 's/magpie-load-[0-9]+/load/; s/merge_thread_[0-9]+/merge/; s/ +\|/|/g' |
  awk -F'|' '{v = $1; sub("%", "", v); k = $2 "|" substr($3, 1, 110); t[k] += v; c[$2] += v}
             END {for (k in c) if (c[k] > 0.05) printf "%6.2f  %s\n", c[k], k; for (k in t) if (t[k] > 0.35) printf "%6.2f  %s\n", t[k], k}' |
  sort -k2,2 -s -k1,1rn
