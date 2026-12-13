#!/bin/bash
# Does an upgrade need a larger machine than the store? The same upgrades in control groups with a memory limit and no
# swap, as a container has. rc -9: the system killed it for its memory. usage: containers.sh <limit> <set> [<limit> <set> ..]
. "$(dirname "$0")/lib.sh"
while [ $# -ge 2 ]; do
  m=$1 s=$2; shift 2
  rm -rf $W/run $W/run.* $O/box.sample.json; cp -a --reflink=always $W/old-$s $W/run; cold
  systemd-run --quiet --scope -p MemoryMax=$m -p MemorySwapMax=0 python3 "$J/sample.py" $W/run $O/box.sample.json /dev/null $O/box-$m-$s.log -- "$B/${NEW:-new}" upgrade --dir $W/run
  # The whole group is killed, also the program that watches: then there is no sample.
  [ -e $O/box.sample.json ] || echo '{"rc": -9, "wall_s": 0, "peak_anon_bytes": 0}' > $O/box.sample.json
  python3 -c 'import json,sys; print(json.dumps({"label": "box-" + sys.argv[2], "bin": sys.argv[4], "set": sys.argv[3], **json.load(open(sys.argv[1]))}))' $O/box.sample.json $m $s ${NEW:-new} | tee -a $O/containers.jsonl
done
rm -rf $W/run
