#!/bin/zsh
# ANU-80 (a cheaper record of the write log: the bytes of a record in blocks of at most 1 MiB): the timed run.
# NOT RUN YET when this was written. A quiet machine on AC power only: no build, no test, no other agent
# (AGENTS.md rule 2). About 1 hour.
#
#   results/anu80/timed.sh <NEW> <OLD>
#     NEW   a checkout of this branch
#     OLD   a checkout of `main` at 4adb084:   git worktree add /tmp/old-4adb084 4adb084
#   Each checkout needs the data sets in its `data/` folder (a link to one copy is enough: ln -s <data> data):
#   small, heavy.
#
# The cases, each for `small` (5 rounds) and `heavy` (3 rounds), old and new back to back in a round:
#   off-os   the cut switch off, WITH a write log (MAGPIE_DURABILITY=os). Old and new both make a record of each
#            batch and append it. New is the record in blocks: what this change did to every store with a log.
#   cut      CUT=1, no write log. Old makes no record (4adb084 is from before the spool); new writes the spool: a
#            record of each batch, the same code. This is the case of F62 that was 5.3% slower on `heavy`, over the
#            rule of 5% (D110), with a peak of 2.7 GiB against 0.8 GiB.
# NOT a case here: the switch off with no log (no record is made, old or new: F62 has it at 0.98 to 1.00).
#
# Result files: /tmp/anu80-timed/round<R>/<old|new>/<case>/magpie-zstd9-b1048576[-cut]-<profile>.json: compare
# `ingest_seconds` and `peak_rss_bytes`. The queries are run and checked too (exit 1 on a wrong answer) but they
# are not the subject: this change adds nothing to a read. Read the END lines of /tmp/anu80-timed/run.log before any
# time: rc must be 0 everywhere. Compare only runs of one round, back to back (F21): the table at the end
# (/tmp/anu80-timed/table.md) has the median of the ratios new/old over the rounds, with the best and the worst.
# The rule (D110): `heavy` with the cut on and no log must not be more than 5% slower than old.
NEW=${1:?a checkout of this branch}
OLD=${2:?a checkout of main at 4adb084}
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=8
unset MAGPIE_TESTING_CUT_TEXTS MAGPIE_TESTING_SCAN_SEARCH MAGPIE_TESTING_RECORD_BLOCK CUT MAGPIE_DURABILITY MASK
OUT=/tmp/anu80-timed
LOG=$OUT/run.log
mkdir -p $OUT
quiet() {
  if ! pmset -g batt | grep -q "AC Power"; then echo "$(date +%T) STOP: not on AC power" >> $LOG; exit 9; fi
}
load() { # root, tag, profile, case (off-os | cut)
  quiet
  local out=$OUT/round$R/$2/$4; mkdir -p $out
  local cut= dur=
  case $4 in cut*) cut=1 ;; esac
  case $4 in *-os) dur=os ;; esac
  echo "$(date +%T) START r$R $2 $3 $4 load=$(sysctl -n vm.loadavg) builds=$(pgrep -f 'rustc|maturin' | wc -l | tr -d ' ')" >> $LOG
  (cd $1 && CUT=$cut MAGPIE_DURABILITY=$dur RESULTS=$out bench/magpie/run.sh $3 zstd9-b1048576) > $out/$3.out 2>&1
  local rc=$? # first: in `echo "$(date) rc=$?"` the `$?` is the status of `date`, always 0
  echo "$(date +%T) END rc=$rc r$R $2 $3 $4" >> $LOG
}
quiet
echo "$(date) start; new $(git -C $NEW rev-parse --short HEAD); old $(git -C $OLD rev-parse --short HEAD)" >> $LOG
# The builds first, so that no round has a build in it.
for root in $OLD $NEW; do (cd $root && cargo build --release -p magpie-bench) || exit 1; done
for R in 1 2 3 4 5; do
  for c in off-os cut; do load $OLD old small $c; load $NEW new small $c; done
done
for R in 1 2 3; do
  for c in off-os cut; do load $OLD old heavy $c; load $NEW new heavy $c; done
done
find $NEW/bench/magpie/index $OLD/bench/magpie/index -mindepth 1 -maxdepth 1 -type d -exec rm -rf {} + 2>/dev/null
echo "$(date +%T) ALL DONE" >> $LOG
# The table: for each data set and case, the load seconds and the peak memory of old and new, and the ratio
# new/old of each round (the median, the best and the worst).
python3 - $OUT <<'PY' | tee $OUT/table.md
import glob, json, re, statistics, sys
out = sys.argv[1]
bad = [l.strip() for l in open(out + "/run.log") if " END rc=" in l and " END rc=0 " not in l]
print("runs that did not end with 0:", bad or "none")
print()
print("| Data set | Case | Rounds | Old, s | New, s | New / old, s | Old peak, MiB | New peak, MiB | New / old, peak |")
print("|---|---|---|---|---|---|---|---|---|")
for profile in ["small", "heavy"]:
    for case in ["off-os", "cut"]:
        rows = []
        for d in sorted(glob.glob(f"{out}/round*")):
            pair = {}
            for who in ["old", "new"]:
                files = glob.glob(f"{d}/{who}/{case}/magpie-*-{profile}.json")
                if len(files) == 1:
                    r = json.load(open(files[0]))
                    pair[who] = (r["ingest_seconds"], r["peak_rss_bytes"] / 2**20)
            if len(pair) == 2:
                rows.append(pair)
        if not rows:
            continue
        span = lambda xs, f: f"{min(xs):{f}} to {max(xs):{f}}"
        ratio = lambda xs: f"{statistics.median(xs):.3f} ({min(xs):.3f} to {max(xs):.3f})"
        secs = [[p[w][0] for p in rows] for w in ["old", "new"]]
        peak = [[p[w][1] for p in rows] for w in ["old", "new"]]
        print(f"| `{profile}` | {case} | {len(rows)} | {span(secs[0], '.2f')} | {span(secs[1], '.2f')} | {ratio([p['new'][0] / p['old'][0] for p in rows])} | {span(peak[0], ',.0f')} | {span(peak[1], ',.0f')} | {ratio([p['new'][1] / p['old'][1] for p in rows])} |")
PY
