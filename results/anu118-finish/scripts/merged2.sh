#!/bin/bash
# After merged.sh, the same program: a normal load of the same data, 4 and 2 CPUs, undo and finalize of the large store, and
# every limit on the memory again.
. "$(dirname "$0")/lib.sh"
until grep -q "MERGED DONE" /var/log/merged.log; do sleep 10; done
(cd /mnt/nvme/src-merged && cargo build --release -p magpie-bench --features magpiedb/test-next-format --target-dir /mnt/nvme/target-next-merged 2>&1 | tail -1) && cp /mnt/nvme/target-next-merged/release/magpie-bench $B/bench15-merged
(cd $B && sha256sum *) > $O/programs.sha256
for s in small heavy real-swe-smith; do
  rm -rf $W/load $W/load.*; cold
  python3 "$J/sample.py" $W/load $O/load.sample.json /dev/null /dev/null -- "$B/bench15-merged" ingest "$D/$s" $W/load $V
  python3 -c 'import json,sys; print(json.dumps({"label": "load-" + sys.argv[2], "bin": "merged", "set": sys.argv[2], **json.load(open(sys.argv[1]))}))' $O/load.sample.json $s | tee -a $O/loads.jsonl
done
rm -rf $W/load $W/load.*
for c in 0-3 0-1; do
  for s in small heavy; do
    rm -rf $W/run $W/run.*; cp -a --reflink=always $W/old-$s $W/run; cold
    taskset -c $c python3 "$J/sample.py" $W/run $O/cpu.sample.json /dev/null $O/cpu-merged-$s-$c.log -- "$B/merged" upgrade --dir $W/run
    python3 -c 'import json,sys; print(json.dumps({"label": "cpus-" + sys.argv[2], "bin": "merged", "set": sys.argv[3], **json.load(open(sys.argv[1]))}))' $O/cpu.sample.json $c $s | tee -a $O/cpus.jsonl
  done
done
timed() { # the seconds of a step back or of the end of it
  python3 -c 'import json,subprocess,sys,time; t = time.monotonic(); r = subprocess.run(sys.argv[2:], capture_output=True, text=True); print(json.dumps({"what": sys.argv[1], "bin": "merged", "set": "scale12m", "rc": r.returncode, "wall_s": round(time.monotonic() - t, 2), "old_copy_bytes": json.loads(r.stdout or "{}").get("oldCopyBytes")}))' "$1" "$B/merged" upgrade "$1" --dir $W/run | tee -a $O/undo.jsonl
}
rm -rf $W/run; cp -a --reflink=always $W/old-scale12m $W/run
"$B/merged" upgrade --dir $W/run > /dev/null 2>&1; cold; timed --undo
"$B/merged" upgrade --dir $W/run > /dev/null 2>&1; cold; timed --finalize
NEW=merged "$J/containers.sh" 1G small 2G small 4G small 6G small 8G small 1G heavy 2G heavy 4G heavy 1G real-swe-smith 2G real-swe-smith 2G small-tail 4G small-tail 2G heavy-tail 8G scale12m 2G scale12m
echo MERGED2 DONE
