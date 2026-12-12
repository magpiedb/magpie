#!/bin/bash
# live load (a commit every 2,000 upserts) of `small`: the builds in turn, the order turns by round
B=$HOME/magpie-work-notes/2026-12-13/bisect; D=$HOME/magpie-work-notes/launch-proof/qw-checkout/data
P=$HOME/Library/LaunchAgents/dev.magpie.dogfood.plist; launchctl bootout gui/$(id -u)/dev.magpie.dogfood; trap 'launchctl bootstrap gui/$(id -u) $P' EXIT
V=(p5 new newside); N=3; mkdir -p $B/log3; W=/tmp/load-steps/lv
for r in $(seq 1 "${1:-5}"); do for i in 0 1 2; do v=${V[$(( (i + r) % N ))]}
  while [ "$(sysctl -n vm.loadavg | awk '{print ($2<3.5)}')" = 0 ] || pgrep -x 'rustc|cargo' >/dev/null; do sleep 5; done
  rm -rf $W; mkdir -p $W; $B/bin/$v live $D/small $W/store zstd9-b1048576 > $B/log3/$v-$r.txt 2>&1; echo "r$r $v exit $?"
  python3 - $B/log3/$v-$r.txt <<'P'
import sys,json,statistics as s
l=[x for x in open(sys.argv[1]) if x.startswith('live ')][0]; j=json.loads(l[5:]); c=j['commit_ms']['all']
print(round(j['ingest_seconds'],2),'s', 'commits',j['commits'],'median ms',round(s.median(c),1),'p95',round(sorted(c)[int(len(c)*.95)],1))
P
done; done; rm -rf $W
