#!/bin/zsh
# One warm process for each run: count the 12 filters again and again; sample it for 25 s once the loop starts.
for P in real-swe-smith small; do
  for RUN in off on on-fuel; do
    MODE=${RUN%%-*}
    OUT=/tmp/g4/prof2-$P-$RUN
    rm -f $OUT.err $OUT.sample
    if [ $RUN = on-fuel ]; then export PROFILE_FUEL=100000000; else unset PROFILE_FUEL; fi
    PROFILE_STORE=/tmp/magpie-search-gate4/index/$P-$MODE PROFILE_QUERIES=/tmp/g4/q10-$P.jsonl PROFILE_N=10000 PROFILE_SECONDS=60 \
      /tmp/magpie-search-gate4/real-search-cols profile --ignored --exact --nocapture > /dev/null 2> $OUT.err &
    for i in $(seq 1 600); do grep -q "LOOP START" $OUT.err 2>/dev/null && break; sleep 0.5; done
    PID=$(grep -o "pid=[0-9]*" $OUT.err | head -1 | cut -d= -f2)
    sleep 2
    sample $PID 25 -file $OUT.sample > /dev/null 2>&1
    wait
  done
done
echo all-done
