#!/bin/bash
# The store with 0.5 GB of write log and no commit: does the OLDER server, that only opens it, run in so little memory? It says
# for each limit: ready after how long, or killed, and the most memory that its group had.
. "$(dirname "$0")/lib.sh"
until grep -q "MERGED2 DONE" /var/log/merged2.log; do sleep 10; done
for m in 1G 1500M 2G; do
  rm -rf $W/run; cp -a --reflink=always $W/old-small-tail $W/run; cold
  systemd-run --quiet --unit open-$m -p MemoryMax=$m -p MemorySwapMax=0 "$B/server14" --dir $W/run --no-ui --http-addr 127.0.0.1:24318 --grpc-addr 127.0.0.1:24317
  t=$SECONDS r="not ready in 200 s"
  while [ $((SECONDS - t)) -lt 200 ]; do
    [ "$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:24318/healthz)" = 200 ] && { r="ready after about $((SECONDS - t)) s"; break; }
    systemctl is-active --quiet open-$m || { r="ended: $(systemctl show -p Result --value open-$m)"; break; }
    sleep 0.5
  done
  echo "the older server, $m: $r; the most memory of its group: $(($(cat /sys/fs/cgroup/system.slice/open-$m.service/memory.peak 2> /dev/null || echo 0) >> 20)) MB"
  systemctl stop open-$m 2> /dev/null; systemctl reset-failed open-$m 2> /dev/null
done | tee $O/open-small.txt
rm -rf $W/run
echo OPEN DONE
