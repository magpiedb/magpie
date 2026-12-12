#!/bin/bash
# The open after a hard stop in the middle of a load with the write log on: SIGKILL after <seconds> of the load of <set>, then
# the time until a server on a copy of the store answers, and for the new build also the open by the library (with its groups:
# a server makes none). usage: replay.sh <set> <seconds for main2> <seconds for the new build> ...
. "$(dirname "$0")/lib.sh"
set=$1; shift
while [ $# -gt 0 ]; do
  for bin in main2 groups; do
    after=$1; shift
    s=$W/replay-$bin; rm -rf "$s"; cat "$D/$set/spans.ndjson" > /dev/null; quiet
    MAGPIE_DURABILITY=disk "$B/$bin" ingest "$D/$set" "$s" $V > /dev/null 2>&1 & pid=$!
    sleep "$after"; kill -9 $pid; wait $pid 2> /dev/null
    wal=$(du -sb "$s/wal" 2> /dev/null | cut -f1); quiet
    if [ $bin = groups ]; then
      cp -a "$s" "$s-lib"; quiet; memory_of "^$B/$bin merge" "$O/replay.mem"
      r=$("$B/$bin" merge "$s-lib" $V); wait $SAMPLER
      echo "{\"bin\": \"$bin\", \"set\": \"$set\", \"opened_by\": \"the library\", \"killed_after_s\": $after, \"log_bytes\": $wal, \"result\": $r, \"peak_anon_bytes\": $(cut -d' ' -f1 "$O/replay.mem")}" | tee -a "$O/replay.jsonl"
      rm -rf "$s-lib"; quiet
    fi
    memory_of "^$B/$bin-server --dir" "$O/replay.mem"
    t0=$(date +%s%N); "$B/$bin-server" --dir "$s" --http-addr 127.0.0.1:43195 --grpc-addr 127.0.0.1:43196 > /dev/null 2>&1 & pid=$!
    until curl -sf http://127.0.0.1:43195/healthz > /dev/null; do kill -0 $pid || break; sleep 0.02; done
    ms=$((($(date +%s%N) - t0) / 1000000))
    n=$(curl -s http://127.0.0.1:43195/v1/count -d '{}'); kill $pid; wait $pid 2> /dev/null; wait $SAMPLER
    echo "{\"bin\": \"$bin\", \"set\": \"$set\", \"killed_after_s\": $after, \"log_bytes\": $wal, \"open_ms\": $ms, \"spans\": $n, \"peak_anon_bytes\": $(cut -d' ' -f1 "$O/replay.mem")}" | tee -a "$O/replay.jsonl"
    rm -rf "$s"
  done
done
echo REPLAY DONE
