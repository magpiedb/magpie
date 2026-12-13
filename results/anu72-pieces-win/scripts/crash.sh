#!/bin/bash
# the crash test with pieces. $1 folder for the results
B=$PWD/target/release/magpie-stress
export CARGO_TERM_COLOR=never
cargo build --release -p magpie-stress 2>&1 | tail -1
mkdir -p $1
run() { local t=$1; shift; "$B" "$@" --work-dir /tmp/crash-$t --out $OUT/$t.json > $OUT/$t.log 2>&1; local e=$?; echo "$t exit $e $(python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); print("pass",r.get("pass"),"kills",r.get("kills"), {k:v for k,v in r.items() if "group" in k or "pointer" in k or "bulk" in k})' $OUT/$t.json 2>&1 | cut -c1-400)"; [ $e = 0 ] || tail -5 $OUT/$t.log; }
OUT=$1
for d in none os disk; do run hist-$d crash --pieces --n 30 --seed 3 --durability $d --workload repeated-history & run long-$d crash --pieces --n 30 --seed 4 --durability $d --workload long-texts & done; wait
for d in os disk; do run sink-$d crash --pieces --sink --n 24 --seed 5 --durability $d --workload repeated-history & run rebuild-$d crash --pieces --rebuild 7 --n 24 --seed 6 --durability $d --workload repeated-history & run upgrade-$d upgrade-crash --pieces --n 16 --seed 7 --durability $d --workload repeated-history & done; run rebuild-none crash --pieces --rebuild 7 --n 24 --seed 6 --durability none --workload repeated-history & wait
