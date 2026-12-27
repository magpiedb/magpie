#!/bin/bash
# The second writer (writer.py) and the second reader (spec.py), both made from the page, against the program:
#   ./second.sh [program]     made-up text only; small (236 spans)
# 1. the program makes the packs `c`, the second writer the packs `w` of the same runs with other free choices
# 2. the program checks every row and list of `w`, and every question on `w` gets the answer of the live store
# 3. the second reader reads both
set -eu -o pipefail
cd "$(dirname "$0")"; N=${1:-tmp/target/release/gate0}; export TMPDIR="$PWD/tmp"
rm -rf tmp/spec; python3 writer.py text tmp/spec.ndjson
{ nice "$N" prep tmp/spec.ndjson tmp/spec 0; nice "$N" live tmp/spec.ndjson tmp/spec/live; nice "$N" make tmp/spec c 64 0 c; nice "$N" questions tmp/spec 1 12; } | cut -c1-200
python3 writer.py make tmp/spec c w
for l in c w; do echo "== $l"; nice "$N" check tmp/spec $l | cut -c1-600; nice "$N" ask tmp/spec $l | tail -2 | cut -c1-600; python3 spec.py tmp/spec $l; done
