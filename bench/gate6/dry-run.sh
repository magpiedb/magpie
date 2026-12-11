#!/bin/sh
# A dry run of the whole gate 6 harness (bench/gate6/run.py): every row once or twice, on tiny inputs, untimed. It
# proves that every command runs, every check reads its files, and the report renders. NOT a result: the manifest
# says dry, the pre-flight is recorded but not enforced, the report says NOT PASS.
# usage: ~/magpie-work-notes/slot.sh bench/gate6/dry-run.sh <folder of the release binaries> [<folder of the base binaries> <base checkout>]
#   With the base build (the four binaries of the base commit, and the worktree they were built from): row K too, the
#   default path, the base build against this build with pieces off on both sides. Without it row K is BLOCKED.
#   GATE6_ONLY=<groups of measure> (GATE6_ONLY=K: row K alone): no sentinel; the other rows are not run.
#   GATE6_TEST_BUILD_JSON=<file of cargo test --release -p magpiedb --no-run --message-format=json>: verify also runs the
#   test executables and the allocator recorder on real data (here: the dev data under the names small and real-lmcache).
#   F3 and F4 get the W values that show their premises on the dry inputs, not the protocol's: F3 512 KiB (the dev data),
#   F4 128 KiB (the bigtrace of 300 and 1,000 spans: the one trace alone outgrows it in both, and it still makes
#   pointers; at 64 KiB and 16 KiB it makes none and the bigtrace fails, results/gate6-small-w/f4-bigtrace.json).
#   The whole dry run is ONE heavy job: run it inside one slot of the shared wrapper (this Mac), as above; its steps
#   then take no slot of their own (GATE6_SLOT=none, the default here). It prints the work folder: delete it when done.
# Data: the `dev` profile (made in data/dev if missing), copied under each of the seven names of the gate.
set -eu
cd "$(dirname "$0")/../.."
BIN=$(cd "${1:?usage: bench/gate6/dry-run.sh <bin dir> [<base bin dir> <base checkout>]}" && pwd)
if [ $# -ge 2 ]; then
  BASE_BIN=$(cd "$2" && pwd)
  BASE_SRC=$(cd "${3:?usage: bench/gate6/dry-run.sh <bin dir> <base bin dir> <base checkout>}" && pwd)
  set -- --base-bin-dir "$BASE_BIN" --base-checkout "$BASE_SRC" --default-rounds 2
else
  set --
fi
[ -f data/dev/spans.ndjson ] || node bench/gen.mjs dev
{ [ -f data/dev/extra.ndjson ] && grep -q '"q22_newest50"' data/dev/truth-extra.json; } || node bench/extra.mjs dev data/dev
[ -f data/dev/q4-ref.ndjson ] || node bench/q4-ref.mjs dev
DRY=$(mktemp -d "${GATE6_DRY_PARENT:-/tmp}/magpie-gate6-dry.XXXXXX")   # GATE6_DRY_PARENT: your own scratch folder
for p in small heavy real-wildchat real-swe-smith real-lmcache-new real-lmcache real-swe-smith-full-history; do
  mkdir -p "$DRY/data/$p"
  cp data/dev/spans.ndjson "$DRY/data/$p/"
  # as on disk today: the full-history set has spans.ndjson only (no truth: parity only); real-* no extra data
  [ "$p" = real-swe-smith-full-history ] || cp data/dev/truth.json data/dev/q4-ref.ndjson "$DRY/data/$p/"
  case "$p" in real-*) ;; *) cp data/dev/extra.ndjson data/dev/truth-extra.json "$DRY/data/$p/" ;; esac
done
G6="python3 -I bench/gate6/run.py"
M=$DRY/work/manifest.json
echo "dry run in $DRY"
$G6 prepare --dry --slot "${GATE6_SLOT:-none}" --bin-dir "$BIN" --data-root "$DRY/data" --work "$DRY/work" --manifest "$M" \
  --load-rounds 2 --query-rounds 2 --query-repeats 1 --per-kind 2 --scale-spans 20000 --stress-secs 3 \
  --f3-writer-bytes 524288 --f4-writer-bytes 131072 "$@"
if [ -n "${GATE6_TEST_BUILD_JSON:-}" ]; then
  $G6 verify --manifest "$M" --test-build-json "$GATE6_TEST_BUILD_JSON"
else
  $G6 verify --manifest "$M"
fi
if [ -n "${GATE6_ONLY:-}" ]; then
  # Only these groups, with no sentinel (row K needs none; another row goes on as after a sentinel loss: DIAGNOSTIC).
  rc=0
  $G6 measure --manifest "$M" --only "$GATE6_ONLY" --after-sentinel-loss || rc=$?
  $G6 report --manifest "$M" --out "$DRY/work/report.md"
  echo "work folder: $DRY (only $GATE6_ONLY, measure exit $rc)"
  exit $rc
fi
# The sentinel exits 5 when it finds a loss (on a busy machine and tiny data it often does); a dry run goes on to
# every row anyway (--after-sentinel-loss: the run is labelled DIAGNOSTIC, as a dry run already is).
src=0
$G6 sentinel --manifest "$M" || src=$?
[ $src = 0 ] || [ $src = 5 ] || exit $src
rc=0
if [ $src = 5 ]; then $G6 measure --manifest "$M" --after-sentinel-loss || rc=$?; else $G6 measure --manifest "$M" || rc=$?; fi
$G6 report --manifest "$M" --out "$DRY/work/report.md"
echo "work folder: $DRY (sentinel exit $src, measure exit $rc)"
exit $rc
