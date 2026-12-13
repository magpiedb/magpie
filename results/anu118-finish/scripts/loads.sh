#!/bin/bash
# The memory of a normal load of the same data, for the stop rule of the design (gate M): one load of each set.
. "$(dirname "$0")/lib.sh"
for s in small heavy real-swe-smith; do
  rm -rf $W/load $W/load.*; cold
  python3 "$J/sample.py" $W/load $O/load-$s.sample.json /dev/null $O/load-$s.log -- "$B/bench15" ingest "$D/$s" $W/load $V
  python3 -c 'import json,sys; print(json.dumps({"label": "load-" + sys.argv[2], "set": sys.argv[2], **json.load(open(sys.argv[1]))}))' $O/load-$s.sample.json $s >> $O/loads.jsonl
  case "$s" in real-*) rm -f $O/load-$s.log ;; esac
done
rm -rf $W/load $W/load.*; cat $O/loads.jsonl
