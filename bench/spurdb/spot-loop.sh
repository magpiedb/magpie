#!/bin/bash
# spot-loop.sh <steps file> <letters...>: runs the small steps of a file on spot machines, one machine after the other,
# until every step ended with exit 0. On 2026-12-12 AWS took each spot machine back after 5 to 34 minutes. A step that
# was not packed into the bucket runs again on the next machine. Log: $NOTES/spot-loop.log
set -uo pipefail
cd "$(dirname "$0")"
F=$1; shift
export NOTES=${NOTES:-$HOME/magpie-work-notes/2026-12-12/anu137}
L=$NOTES/spot-loop.log
say() { echo "$(date -u +%T) $*" >> "$L"; }
left=$(mktemp); grep -vE '^ *(#|$)' "$F" > "$left"
done_steps() { tar -xzOf "$NOTES/out-$1.tar.gz" ./steps.txt 2> /dev/null | awk '$2 == "end" && $5 == 0 {print $3}'; }
for m in "$@"; do
  [ -s "$left" ] || break
  ok=
  for try in 1 2 3 4 5 6; do
    M=$m TYPE=c7gd.4xlarge AZS="us-east-1f us-east-1c us-east-1b us-east-1d us-east-1a" TRIES=1 MARKET=spot ./aws.sh launch >> "$L" 2>&1 && { ok=1; break; }
    M=$m TYPE=m7gd.4xlarge AZS="us-east-1c us-east-1d us-east-1b" TRIES=1 MARKET=spot ./aws.sh launch >> "$L" 2>&1 && { ok=1; break; }
    sleep 120
  done
  [ -n "$ok" ] || { say "no spot machine for $m"; continue; }
  M=$m ./aws.sh wait-ssm >> "$L" 2>&1
  M=$m ./steps.sh "$left" >> "$L" 2>&1
  bad=0
  while true; do
    sleep 30
    s=$(M=$m ./aws.sh ssm 'echo alive; ls /mnt/nvme/queue | wc -l; cat /mnt/nvme/out/steps.txt 2> /dev/null | tail -1' 30 2> /dev/null)
    if echo "$s" | grep -q alive; then bad=0; else bad=$((bad + 1)); [ $bad -ge 4 ] && { say "$m is lost"; break; }; continue; fi
    if [ "$(echo "$s" | sed -n 2p)" = 0 ] && echo "$s" | tail -2 | grep -q ' end '; then sleep 20; say "$m: all steps ended"; break; fi
  done
  M=$m ./aws.sh fetch >> "$L" 2>&1
  for n in $(done_steps "$m"); do sed -i '' "/^$n /d" "$left"; say "done on $m: $n"; done
  [ $bad -lt 4 ] && M=$m ./aws.sh end >> "$L" 2>&1
done
say "left: $(cut -d' ' -f1 "$left" | tr '\n' ' ')"; echo "exit 0" >> "$L"
