#!/bin/bash
# Plants each bug in the sources of a CLEAN checkout, runs tests/score_joins.rs, and says which tests failed.
# BINS=<a new folder> plant.sh build, then BINS=<the same> plant.sh run.
set -uo pipefail
cd "$(dirname "$0")/../.."
if [ "$1" = run ]; then
  for name in "$BINS"/*.name; do
    out=$(cd crates/core && "${name%.name}" --test-threads=4 2>&1)
    echo "$(cat "$name"): $(grep -E '^test [^r].*FAILED' <<<"$out" | sed 's/^test //; s/ \.\.\. FAILED//' | paste -sd, | grep . || echo 'no test failed')"
  done
  exit
fi
mkdir -p "$BINS"; n=0
plant() { # name, file, old text, new text
  cp "$2" "$BINS/before"
  python3 - "$2" "$3" "$4" <<'PY' || exit 1
import sys
p, old, new = sys.argv[1:]
s = open(p).read()
assert s.count(old) == 1, (p, old, s.count(old))
open(p, 'w').write(s.replace(old, new))
PY
  if cargo test --release -p magpiedb --test score_joins --no-run > "$BINS/log" 2>&1; then
    cp "$(sed -n 's/.*Executable.*(\(.*\))$/\1/p' "$BINS/log")" "$BINS/$((++n))"; echo "$1" > "$BINS/$n.name"
  else echo "$1: DOES NOT BUILD"; tail -5 "$BINS/log"; fi
  cp "$BINS/before" "$2"
}
plant "no bug" crates/core/src/idset.rs 'const WALK: usize = 16;' 'const WALK: usize = 16; '
I=crates/core/src/idset.rs Q=crates/core/src/query.rs A=crates/core/src/score_agg.rs
plant "the end of the time range is in it" $I 'to.is_none_or(|to| v < to)' 'to.is_none_or(|to| v <= to)'
plant "a deleted score counts" $I '!seg.is_deleted(doc) && !ids.contains(id)' '!ids.contains(id)'
plant "a text too long for a term is found" $I 'if v.len() <= MAX_TERM {' 'if v.len() <= MAX_TERM * 2 {'
plant "only the first score condition" $Q 'for sc in scores {
            few = self' 'for sc in &scores[..1] {
            few = self'
plant "no score in the few traces is no refusal (list)" $Q 'ids if ids.is_empty() && rest.iter().any(Plan::can_refuse) =>' 'ids if ids.is_empty() && false =>'
plant "no score in the few traces is no refusal (sum)" $A 'match facts.traces.is_empty() &&' 'match false && facts.traces.is_empty() &&'
plant "never from the few traces (the cost of before)" $Q "if terms.is_empty() || self.term_files.is_none() {" "if !terms.is_empty() || self.term_files.is_none() {"
