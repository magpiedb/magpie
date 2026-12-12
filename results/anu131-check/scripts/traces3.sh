#!/bin/bash
# The winner traced (probe3: try3 with the timestamps): 8 workers, groups of 128 MiB, the one caller of today and 4 reader
# threads. What holds the wall clock then?
. /mnt/nvme/job/lib.sh
J=/mnt/nvme/job
export PBIN=probe3 MODE=sched
W="TRY_THREADS=8 TRY_GROUP_MB=128 TRY_HEAP_MB=512 TRY_COMMIT_MB=8192 TRY_QUEUE_MB=8192 TRY_ROOM_MB=256 TRY_WAITING=1"
for s in small real-wildchat heavy; do
  for r in 0 4; do
    l=win-$s-r$r-sched k=$W; [ $r = 0 ] || k="$W TRY_READERS=$r"
    bash $J/trace.sh $s none $l $k | head -1 | cut -c1-200
    (cd $J && python3 critical.py /mnt/nvme/trace/$l "$O/critical-$l.json" > "$O/critical-$l.txt"; gzip -c /mnt/nvme/trace/$l/stages.tsv > $O/stages/$l.tsv.gz; cp /mnt/nvme/trace/$l/path.tsv.gz $O/stages/$l.path.tsv.gz) 2> "$O/analysis-$l.err"
  done
done
echo done > "$O/traces3.done"
