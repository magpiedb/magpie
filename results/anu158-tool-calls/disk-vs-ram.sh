#!/bin/bash
# The same test programs with their stores on the drive and on a RAM disk (scripts/ram.sh), in turn, one at a time.
#   results/anu158-tool-calls/disk-vs-ram.sh [rounds] > results/anu158-tool-calls/disk-vs-ram.txt
# One line for each run: round, file, place, exit code, seconds (wall, user, system), tests that passed, load of the machine.
set -eu
cd "$(dirname "$0")/../.."
files=${FILES:-smoke purge delete previews copies pointers rebuild scores second_writer}
bins=$(cargo test --release -p magpiedb --no-run --message-format=json $(printf -- '--test %s ' $files) 2>/dev/null |
  python3 -c 'import json,sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("executable"): print(m["target"]["name"] + "=" + m["executable"])')
[ -n "$bins" ]
out=$(mktemp); trap 'rm -f "$out"' EXIT
top=$PWD; cd crates/core
for round in $(seq "${1:-2}"); do for file in $files; do for place in drive ram; do
  bin=$(echo "$bins" | sed -n "s/^$file=//p"); run=; [ $place = drive ] || run=$top/scripts/ram.sh
  code=0; /usr/bin/time -p $run "$bin" --test-threads=4 > "$out" 2>&1 || code=$?
  echo "$round $file $place exit=$code $(grep -E '^(real|user|sys) ' "$out" | tr '\n' ' ')passed=$(grep -c '\.\.\. ok' "$out") load=$(uptime | sed 's/.*averages*: //; s/[ ,].*//')"
done; done; done
