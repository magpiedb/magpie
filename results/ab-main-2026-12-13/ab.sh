#!/bin/bash
# Fallback of row K (main session, 2026-12-06): does today's main (51d62d4d) keep the speed of the code the
# published numbers were measured on (4ac8f75)? PIECES=0, zstd9-b1048576, small, heavy, real-wildchat; 3 rounds,
# the side order alternates; one target folder per commit (prebuilt). Pass: load and each query p50 at most 1.05x
# of base, and every answer right (run.sh exits 1 on a wrong answer). Timed: waits for a quiet machine first.
set -u
AB=$HOME/magpie-work-notes/2026-12-13/ab
LOG=$AB/ab.log
quiet() {  # no build, load1 < 3, AC power; at most 60 min of waiting
  local i=0
  while :; do
    local busy; busy=$(pgrep -x 'rustc|cargo' 2>/dev/null | wc -l | tr -d ' ')
    local l1; l1=$(sysctl -n vm.loadavg | awk '{print $2}')
    local ac; ac=$(pmset -g batt | head -1 | grep -c "AC Power")
    if [ "$busy" = 0 ] && [ "$ac" = 1 ] && awk "BEGIN{exit !($l1 < 3)}"; then
      echo "$(date '+%F %T') quiet: load1 $l1" >> "$LOG"; return 0
    fi
    i=$((i+1)); [ $i -gt 120 ] && { echo "$(date '+%F %T') NOT QUIET after 60 min: builds $busy load1 $l1 ac $ac" >> "$LOG"; return 1; }
    sleep 30
  done
}
echo "$(date '+%F %T') start" >> "$LOG"
for r in 1 2 3 4 5 6; do
  if [ $((r % 2)) = 1 ]; then order="new base"; else order="base new"; fi
  for set in small heavy real-wildchat; do
    for side in $order; do
      quiet || { echo "$(date '+%F %T') stop: not quiet" >> "$LOG"; echo "ab exit 4" > "$AB/ab.done"; exit 4; }
      out=$AB/res/$side-r$r
      mkdir -p "$out"
      t0=$(date +%s)
      (cd "$AB/$side" && RESULTS="$out" PIECES=0 FAIR_PREBUILT=1 bench/magpie/run.sh "$set" zstd9-b1048576) > "$out/$set.log" 2>&1
      rc=$?
      echo "$(date '+%F %T') r$r $set $side exit $rc ($(( $(date +%s) - t0 )) s)" >> "$LOG"
    done
  done
done
echo "$(date '+%F %T') end" >> "$LOG"
echo "ab exit 0" > "$AB/ab.done"
