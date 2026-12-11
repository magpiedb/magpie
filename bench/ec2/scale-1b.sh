#!/bin/bash
# One long scale load on its machine that needs no laptop (ANU-89, the 1 B run with the fix):
#   B=<bucket> RUN=<run> [SHUTDOWN=1] bash /mnt/nvme/tools/bench/ec2/scale-1b.sh <sha12> <name> <spans> <perf span counts>...
# Started by `aws.sh start` as a systemd unit, as root. A login of the laptop ends after some hours (2026-12-11 it
# ended during a load and blocked the fetch), so the machine saves its results itself:
#  1. the perf watcher (scale-perf.sh) at the given span counts; after the reports of each point it packs out/ into
#     the bucket (pack-out.sh, installed by the user data as magpie-pack-out; the machine also packs every 20 min);
#  2. the step of `scale-run.sh plan` (STEPS=<name>:<spans>:1000, 8 indexing threads, the other flags as F106): the
#     load (a row per commit: commit_parts), the 17 checked queries in 8 runs, the 8-thread mix, du, a cold and a warm
#     reopen, then the store is deleted;
#  3. a guard: when the load writes no new progress line for STALL_S seconds (45 min) before its end, the load is
#     killed (the step then fails, and the end below runs);
#  4. the end: out/ is packed into the bucket (3 tries). With SHUTDOWN=1 and a pack that worked, the machine shuts
#     down (its shutdown behavior is terminate) and costs nothing more; a pack that failed leaves the machine to the
#     dead-man switch, which packs once more at the shutdown.
# Times and exit codes: out/scale-1b-<name>-<sha12>.notes; a JSON line per step: out/scale-run-<sha12>.jsonl (scale-run.sh).
set -uo pipefail
C=$1 NAME=$2 SPANS=$3
shift 3
: "${B:?bucket}" "${RUN:?run}"
O=/mnt/nvme/out
T=/mnt/nvme/tools/bench/ec2
NOTE=$O/scale-1b-$NAME-$C.notes
LOG=$O/scale-$NAME-$C.log
STALL_S=${STALL_S:-2700}
PACK="/usr/local/bin/magpie-pack-out $B $RUN light"
note() { echo "$(date -u +%FT%TZ) $*" >> "$NOTE"; }
note "start: $SPANS spans as $NAME, code $C, perf at $*, shutdown at the end: ${SHUTDOWN:-0}"

PACK="$PACK" bash "$T/scale-perf.sh" "$NAME" "$LOG" "$@" &
watcher=$!
(
  last="" since=$(date +%s)
  while sleep 60; do
    grep -aq '^ingest done' "$LOG" 2> /dev/null && exit 0
    cur=$(grep -aE '^\[ *[0-9]+s\] spans' "$LOG" 2> /dev/null | tail -1)
    [ "$cur" != "$last" ] && { last=$cur; since=$(date +%s); }
    if [ -n "$last" ] && [ $(( $(date +%s) - since )) -ge "$STALL_S" ]; then
      p=$(pgrep -n '^magpie-scale-')
      note "guard: no progress line for ${STALL_S} s (last: $last): the load (pid ${p:-none}) is killed"
      [ -n "$p" ] && kill "$p"
      exit 1
    fi
  done
) &
guard=$!

t0=$(date +%s)
STEPS="$NAME:$SPANS:1000" bash "$T/scale-run.sh" plan "$C" 8
rc=$?
note "step: exit $rc after $(( $(date +%s) - t0 )) s"
kill "$guard" 2> /dev/null
wait "$watcher"
note "perf watcher: exit $?"

packed=""
for i in 1 2 3; do
  if $PACK >> "$NOTE" 2>&1; then packed=1; break; fi
  sleep 30
done
note "pack at the end: $([ -n "$packed" ] && echo ok || echo FAILED)"
if [ "${SHUTDOWN:-0}" = 1 ] && [ -n "$packed" ]; then
  note "shutdown now (the run is done; the shutdown packs once more)"
  shutdown -h now
fi
exit "$rc"
