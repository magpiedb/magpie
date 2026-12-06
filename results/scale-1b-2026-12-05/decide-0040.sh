#!/bin/bash
# At 00:40 UTC (main session's rule): if the projection of the last 20 min says 1 B comes after 01:05 UTC, move the
# stop from 01:15 to 01:45 UTC and the dead-man switch to 03:30 UTC.
L=/mnt/nvme/out/scale-1b-1k-4ac8f753dcdd.log N=/mnt/nvme/out/scale-run-4ac8f753dcdd.notes
grep -q "ingest done" $L && { echo "$(date -u +%FT%TZ) 00:40 check: the load had ended" >> $N; exit 0; }
read t1 s1 < <(grep -E '^\[' $L | tail -n1 | sed -E 's/^\[ *([0-9]+)s\] spans +([0-9]+).*/\1 \2/')
read t0 s0 < <(grep -E '^\[' $L | awk -v t=$t1 'match($0, /^\[ *[0-9]+s\]/) {x = substr($0, RSTART, RLENGTH); gsub(/[^0-9]/, "", x); if (x + 0 >= t - 1200) {print; exit}}' | sed -E 's/^\[ *([0-9]+)s\] spans +([0-9]+).*/\1 \2/')
[ -n "$t0" ] && [ -n "$s0" ] && [ "$t1" -gt "$t0" ] && rate=$(( (s1 - s0) / (t1 - t0) )) || rate=1; [ $rate -gt 0 ] || rate=1
eta=$(( $(date +%s) + (1000000000 - s1) / rate )); lim=$(date -u -d '2026-12-06 01:05:00 UTC' +%s)
msg="00:40 check: $s1 spans, $rate spans/s over the last 20 min, 1 B projected at $(date -u -d @$eta +%TZ)"
if [ $s1 -lt 1000000000 ] && [ $eta -gt $lim ]; then
  systemctl stop stop-load-0115.timer
  systemd-run --unit=stop-load-0145 --on-calendar='2026-12-06 01:45:00 UTC' bash /mnt/nvme/stop-load.sh 01:45
  shutdown -h +$(( ( $(date -u -d '2026-12-06 03:30:00 UTC' +%s) - $(date +%s) ) / 60 ))
  echo "$(date -u +%FT%TZ) $msg: after 01:05, so the stop moved to 01:45 UTC and the dead-man to about 03:30 UTC ($(shutdown --show 2>&1 | head -1))" >> $N
else echo "$(date -u +%FT%TZ) $msg: the stop stays at 01:15 UTC" >> $N; fi
