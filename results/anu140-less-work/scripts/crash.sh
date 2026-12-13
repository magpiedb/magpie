#!/bin/bash
# The crash test with texts that repeat (each span holds the texts of its trace until then), with and without the groups
# of a bulk load (the tool takes random limits for every second store). usage: crash.sh <magpie-stress> <folder for the results>
set -u
bad=0
mkdir -p "$2"
for d in none os disk; do for seed in 1 2; do
  "$1" crash --n 40 --seed $seed --durability $d --workload repeated-history --tag "anu140-$d-$seed" --out "$2/$d-$seed.json" > /dev/null || { echo "FAILED: $d, seed $seed"; bad=1; }
  node -e 'const r = JSON.parse(require("fs").readFileSync(process.argv[1])); console.log(process.argv[1].split("/").pop(), "pass", r.pass, "texts from an earlier one, bytes:", r.texts_from_earlier_in_the_parent.join(", "))' "$2/$d-$seed.json"
done; done
exit $bad
