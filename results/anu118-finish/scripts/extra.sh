#!/bin/bash
# What gate M needs next to the runs of final.sh: the memory of a normal load of the same data (the stop rule of the design), the
# upgrade with 2 and 4 CPUs, a store that has commits AND a write log, and the undo and the finalize of the large store.
. "$(dirname "$0")/lib.sh"
while pgrep -f scripts/final.sh > /dev/null; do sleep 5; done
for s in small heavy real-swe-smith; do
  rm -rf $W/load $W/load.*; cold
  python3 "$J/sample.py" $W/load $O/load-$s.sample.json /dev/null $O/load-$s.log -- "$B/bench15" ingest "$D/$s" $W/load $V
  python3 -c 'import json,sys; print(json.dumps({"label": "load-" + sys.argv[2], "set": sys.argv[2], **json.load(open(sys.argv[1]))}))' $O/load-$s.sample.json $s >> $O/loads.jsonl
  case "$s" in real-*) rm -f $O/load-$s.log ;; esac
done
rm -rf $W/load $W/load.*; cat $O/loads.jsonl
# The same programs on 4 and on 2 of the 16 CPUs (the memory of the machine stays 64 GB).
for c in 0-3 0-1; do
  for s in small heavy; do
    for p in main new; do
      rm -rf $W/run $W/run.*; cp -a --reflink=always $W/old-$s $W/run; cold
      taskset -c $c python3 "$J/sample.py" $W/run $O/cpu.sample.json /dev/null $O/cpu-$p-$s-$c.log -- "$B/$p" upgrade --dir $W/run
      python3 -c 'import json,sys; print(json.dumps({"label": "cpus-" + sys.argv[2], "bin": sys.argv[3], "set": sys.argv[4], **json.load(open(sys.argv[1]))}))' $O/cpu.sample.json $c $p $s | tee -a $O/cpus.jsonl
    done
  done
done
# A store with the 809,982 spans of `small` in commits and a write log on top: a server of format 14 on it takes exports over
# OTLP and is killed while it does, so the log has what its last commit does not have.
rm -rf $W/old-small-both; cp -a --reflink=always $W/old-small $W/old-small-both
python3 "$J/writes.py" "$B/server14" $W/old-small-both
for r in 1 2 3; do one "r$r-new-small-both" new small-both; done
# The way back and the end of it, on the large store.
if [ -d $W/old-scale12m ]; then
  rm -rf $W/run; cp -a --reflink=always $W/old-scale12m $W/run
  "$B/new" upgrade --dir $W/run > /dev/null 2>&1; cold
  "$B/new" upgrade --undo --dir $W/run | tee -a $O/undo.jsonl
  "$B/new" upgrade --dir $W/run > /dev/null 2>&1; cold
  "$B/new" upgrade --finalize --dir $W/run | tee -a $O/undo.jsonl
  rm -rf $W/run
fi
echo EXTRA DONE
