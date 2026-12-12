#!/bin/bash
# Which change made the load slower? ingest only, real-wildchat, every version in turn, the order turns by round
B=$HOME/magpie-work-notes/2026-12-13/bisect; D=$HOME/magpie-work-notes/launch-proof/qw-checkout/data
P=$HOME/Library/LaunchAgents/dev.magpie.dogfood.plist; launchctl bootout gui/$(id -u)/dev.magpie.dogfood; trap 'launchctl bootstrap gui/$(id -u) $P' EXIT
export MAGPIE_BENCH_PIECES=0; V=($VERSIONS); N=${#V[@]}
for r in $(seq 1 "${1:-8}"); do for i in $(seq 0 $((N-1))); do v=${V[$(( (i + r*2) % N ))]}; [ -x $B/bin/$v ] || continue
  while [ "$(sysctl -n vm.loadavg | awk '{print ($2<3.5)}')" = 0 ] || pgrep -x 'rustc|cargo' >/dev/null; do sleep 5; done
  for s in ${2:-real-wildchat}; do rm -rf /tmp/load-steps/bis; mkdir -p /tmp/load-steps/bis; o=$B/log2/$v-$s-$r.txt; mkdir -p $B/log
  $B/bin/$v ingest $D/$s /tmp/load-steps/bis/store zstd9-b1048576 > $o 2>&1; echo "r$r $v $s exit $?"; done; done; done
rm -rf /tmp/load-steps/bis; touch $B/done2
