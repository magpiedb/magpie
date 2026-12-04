#!/bin/zsh
# F80 (ANU-72, schema 13): the bytes of fresh loads, before (schema 12, main at b001f2a) and after (schema 13), and
# the answer checks. No times: other builders share the machine.
#   run.sh <base|s13> <set> <off|on>        V=zstd9-b1048576-one: both indexes merged into one segment after the
#   load (bench/magpie/src/main.rs `one_segment`), so two builds compare with the same segments; the files then end
#   in -one, and NOQUERY=1 leaves out the answers (checked on the plain loads of the same data).
# Loads data/<set> with magpie-bench (default doc store zstd9-b1048576), then disk::parts right after the load into
# results/schema13/parts-<build>-<set>-<mode>.json, then the answers: Q1..Q8 (each query once), and on `small` the
# extra load and Q12..Q23. The bench result files stay in $TMPD/run (they hold times of a busy machine); ledger.py
# writes their checks without text. The store is deleted at the end.
# Binaries: $TMPD/<build>/magpie-bench and $TMPD/<build>/magpiedb-tests (copies of `cargo build --release -p
# magpie-bench` and of the lib test binary of `cargo test --release -p magpiedb --lib --no-run` of that build), so a
# later build does not change them.
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/s13}
B=$1; P=$2; MODE=$3; V=${V:-zstd9-b1048576}
T=$MODE; [ "$V" = zstd9-b1048576 ] || T=$MODE-${V#zstd9-b1048576-}
BIN=$TMPD/$B/magpie-bench; LIB=$TMPD/$B/magpiedb-tests
S=$TMPD/index/$B-$P-$T; R=$TMPD/run/$B-$P-$T-result.json
mkdir -p "$TMPD/index" "$TMPD/run"; rm -rf "$S" "$S.ingest.json" "$S.extra.json" "$R"
[ $MODE = on ] && export MAGPIE_BENCH_PIECES=1 || export MAGPIE_BENCH_PIECES=0
export MAGPIE_BENCH_RUNS=1
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
step() { local name=$1; shift; "$@" > "$TMPD/run/$B-$P-$T-$name.txt" 2>&1; local rc=$?; log "$name $B $P $T rc=$rc"; return $rc; }
log "START $B $P $T"
step ingest nice -n 15 "$BIN" ingest "$REPO/data/$P" "$S" $V || exit 1
DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$REPO/results/schema13/parts-$B-$P-$T.json step parts nice -n 15 "$LIB" disk::parts --ignored --exact || exit 1
cp "$S.ingest.json" "$TMPD/run/$B-$P-$T-ingest.json"
[ "${NOQUERY:-0}" = 1 ] || step query nice -n 15 "$BIN" query "$REPO/data/$P" "$S" $V $P "$R" || exit 1
if [ $P = small ]; then
  step extra nice -n 15 "$BIN" extra "$REPO/data/$P" "$S" $V || exit 1
  cp "$S.extra.json" "$TMPD/run/$B-$P-$T-extra.json"
  step query-extra nice -n 15 "$BIN" query-extra "$REPO/data/$P" "$S" $V $P "$R" || exit 1
fi
rm -rf "$S" "$S.ingest.json" "$S.extra.json"
log "DONE $B $P $T"
