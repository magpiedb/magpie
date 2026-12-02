#!/bin/zsh
# The check of results/anu80/timed.sh (review of ANU-80, finding 2): it must FAIL CLOSED. No real load and no build:
# a stub `cargo` and two fake checkouts whose `bench/magpie/run.sh` writes a made-up result file in a moment.
#
#   results/anu80/timed-check.sh [<timed script>]      default: timed.sh next to this file. Exit 0: every case holds.
#
# Cases: (a) one load exits 1 early, (b) one load exits 1 late: the run stops with exit 1 and prints no ratio;
# (c) every load exits 0 but one answer is not ok: exit 1, no ratio; (d) a clean run: exit 0 and the table; (e) the
# report alone on the folder of a stopped run: exit 1, no ratio. The timed runs of this check write their run
# folders under /tmp/anu80-timed, as a real run does (each run its own folder).
T=${1:-$(cd "$(dirname "$0")" && pwd)/timed.sh}
REPORT=$(cd "$(dirname "$0")" && pwd)/report.py
F=$(mktemp -d /tmp/anu80-timed-check-XXXXXX)
mkdir -p $F/bin
cat > $F/bin/cargo <<'EOF'
#!/bin/sh
exit 0
EOF
chmod +x $F/bin/cargo
for r in old new; do
  mkdir -p $F/$r/bench/magpie
  (cd $F/$r && git init -q && git -c user.email=t@t -c user.name=t commit -q --allow-empty -m "fake $r")
  cat > $F/$r/bench/magpie/run.sh <<'EOF'
#!/bin/sh
# A stub of bench/magpie/run.sh: writes a result file and runs nothing. FAKE_FAIL="<root> <profile> <case>": that load
# exits 1 (after it wrote its file). FAKE_BAD="<root> <profile> <case>": that load has a wrong answer, and exits 0.
here=$(cd "$(dirname "$0")/../.." && pwd); root=$(basename "$here")
p=$1; tag=; [ "${CUT:-}" = 1 ] && tag=-cut
case=off; [ "${CUT:-}" = 1 ] && case=cut; [ "${MAGPIE_DURABILITY:-}" = os ] && case=$case-os
secs=10; [ $root = new ] && secs=9
bad=0; [ "${FAKE_BAD:-}" = "$root $p $case" ] && bad=1
python3 - "$RESULTS/magpie-zstd9-b1048576$tag-$p.json" "$secs" "$bad" <<'PY'
import json, sys
qs = ["Q1","Q2","Q3","Q4","Q5","Q6","Q7","Q8","Q12","Q13","Q14","Q15","Q16a","Q16b","Q17","Q18","Q19","Q20","Q21a","Q21b","Q22","Q23"]
d = {"ingest_seconds": float(sys.argv[2]), "peak_rss_bytes": 900 << 20, "queries": {q: {"ok": True} for q in qs}, "extra": {"extra_seconds": 1.0}}
if sys.argv[3] == "1":
    d["queries"]["Q3"]["ok"] = False
json.dump(d, open(sys.argv[1], "w"))
PY
[ "${FAKE_FAIL:-}" = "$root $p $case" ] && exit 1
exit 0
EOF
  chmod +x $F/$r/bench/magpie/run.sh
done
failed=0
check() { # name, wanted exit status, wanted table (yes | no), env...
  local name=$1 want=$2 table=$3; shift 3
  env PATH=$F/bin:$PATH "$@" zsh $T $F/new $F/old > $F/out.txt 2>&1
  local rc=$?
  local has=no; grep -q "New / old" $F/out.txt && has=yes
  if [ $rc -eq $want ] && [ $has = $table ]; then echo "ok    $name: exit $rc, table $has"
  else echo "WRONG $name: exit $rc (wanted $want), table $has (wanted $table)"; failed=1; fi
}
check "(a) a load exits 1 early (new small cut)" 1 no FAKE_FAIL="new small cut"
STOPPED=$(sed -n 's/^run folder: //p' $F/out.txt)
check "(b) a load exits 1 late (new heavy cut)" 1 no FAKE_FAIL="new heavy cut"
check "(c) every load exits 0, one answer is not ok (new heavy cut)" 1 no FAKE_BAD="new heavy cut"
check "(d) a clean run" 0 yes
if [ -n "$STOPPED" ]; then
  python3 $REPORT $STOPPED > $F/report.txt 2>&1
  rc=$?
  if [ $rc -eq 1 ] && ! grep -q "New / old" $F/report.txt; then echo "ok    (e) the report on the folder of the stopped run: exit 1, no ratio"
  else echo "WRONG (e) the report on the folder of the stopped run: exit $rc"; failed=1; fi
else
  echo "WRONG (e): the script did not name its run folder"; failed=1
fi
rm -rf $F
exit $failed
