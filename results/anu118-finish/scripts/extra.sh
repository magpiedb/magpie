#!/bin/bash
# What gate M needs next to the runs of final.sh: the memory of a normal load of the same data (the stop rule of the design), the
# upgrade with 2 and 4 CPUs, a store that has commits AND a write log, and the undo and the finalize of the large store.
. "$(dirname "$0")/lib.sh"
"$J/loads.sh"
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
timed() { # the seconds of a step back or of the end of it
  python3 -c 'import json,subprocess,sys,time; t = time.monotonic(); r = subprocess.run(sys.argv[2:], capture_output=True, text=True); print(json.dumps({"what": sys.argv[1], "set": "scale12m", "rc": r.returncode, "wall_s": round(time.monotonic() - t, 2), "old_copy_bytes": json.loads(r.stdout or "{}").get("oldCopyBytes")}))' "$1" "$B/new" upgrade "$1" --dir $W/run | tee -a $O/undo.jsonl
}
if [ -d $W/old-scale12m ]; then
  rm -rf $W/run; cp -a --reflink=always $W/old-scale12m $W/run
  "$B/new" upgrade --dir $W/run > /dev/null 2>&1; cold
  timed --undo
  "$B/new" upgrade --dir $W/run > /dev/null 2>&1; cold
  timed --finalize
  rm -rf $W/run
fi
"$J/containers.sh" 1G small 2G small 4G small 1G heavy 2G heavy 4G heavy 1G real-swe-smith 2G real-swe-smith 8G scale12m 2G scale12m
echo EXTRA DONE
