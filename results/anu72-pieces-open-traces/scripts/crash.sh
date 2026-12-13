#!/bin/bash
# The crash test with pieces (ANU-72 step C): the runs of results/anu72-pieces-win/scripts/crash.sh with fewer kills, and
# runs that push the tables of the traces out after every 1 or 3 batches and load them again (STRESS_PUSH_OUT), and runs
# with an account of 128 KiB for the writer, where the tables go and no load has room.
# $1: magpie-stress, $2: a folder for the results, $3: a folder for the stores
B=$1 OUT=$2 W=$3
mkdir -p $OUT $W
run() { local t=$1; shift; "$B" "$@" --pieces --work-dir $W/crash-$t --out $OUT/$t.json > $OUT/$t.log 2>&1; local e=$?; echo "$t exit $e $(python3 -c 'import json,sys; r=json.load(open(sys.argv[1])); print("pass",r.get("pass"),"kills",r.get("kills"),"tables out",r["tables_of_the_children"]["pushed_out"],"loaded",r["tables_of_the_children"]["loaded"])' $OUT/$t.json 2>&1 | cut -c1-200)"; [ $e = 0 ] || tail -5 $OUT/$t.log; }
H="--workload repeated-history"
for d in none os disk; do run hist-$d crash --n 12 --seed 23 --durability $d $H; done
for d in none os disk; do STRESS_PUSH_OUT=1 run out-$d crash --n 16 --seed 24 --durability $d $H; done
STRESS_WRITER_BYTES=131072 run small-w-os crash --n 12 --seed 28 --durability os $H
for d in os disk; do STRESS_PUSH_OUT=3 run sink-$d crash --sink --n 12 --seed 25 --durability $d $H; done
STRESS_PUSH_OUT=3 run rebuild-os crash --rebuild 7 --n 12 --seed 26 --durability os $H
run upgrade-os upgrade-crash --n 12 --seed 27 --durability os $H
