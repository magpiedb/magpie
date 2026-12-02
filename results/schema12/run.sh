#!/bin/zsh
# F72 (ANU-72, schema 12): the bytes of fresh loads and the answer checks. No times: other builders share the machine.
#   run.sh <set> <off|on> [variant]      (variant: default zstd9-b1048576; zstd19-b1048576-one = options a + b)
# Loads data/<set> with magpie-bench, then disk::parts right after the load (and after the merge of a -one variant)
# into results/schema12/parts-<variant>-<set>-<mode>.json, then the answers: Q1..Q8 (each query once), and on `small`
# the extra load and Q12..Q23. The bench result files stay in $TMPD/run (they hold times of a busy machine); ledger.py
# writes their checks without text. The store is deleted at the end.
# Binaries: $TMPD/magpie-bench and $TMPD/magpiedb-tests (copies of `cargo build --release -p magpie-bench` and of the
# lib test binary of `cargo test --release -p magpiedb --lib --no-run`), so a later build does not change them.
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/s12}
BIN=$TMPD/magpie-bench; LIB=$TMPD/magpiedb-tests
P=$1; MODE=$2; V=${3:-zstd9-b1048576}
S=$TMPD/index/$V-$P-$MODE; R=$TMPD/run/$V-$P-$MODE-result.json
mkdir -p "$TMPD/index" "$TMPD/run"; rm -rf "$S" "$S.ingest.json" "$S.extra.json" "$R"
[ $MODE = on ] && export MAGPIE_BENCH_PIECES=1 || export MAGPIE_BENCH_PIECES=0
export MAGPIE_BENCH_RUNS=1
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
step() { local name=$1; shift; "$@" > "$TMPD/run/$V-$P-$MODE-$name.txt" 2>&1; local rc=$?; log "$name $V $P $MODE rc=$rc"; return $rc; }
log "START $V $P $MODE"
step ingest "$BIN" ingest "$REPO/data/$P" "$S" $V || exit 1
DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$REPO/results/schema12/parts-$V-$P-$MODE.json step parts "$LIB" disk::parts --ignored --exact || exit 1
cp "$S.ingest.json" "$TMPD/run/$V-$P-$MODE-ingest.json"
step query "$BIN" query "$REPO/data/$P" "$S" $V $P "$R" || exit 1
if [ $P = small ]; then
  step extra "$BIN" extra "$REPO/data/$P" "$S" $V || exit 1
  cp "$S.extra.json" "$TMPD/run/$V-$P-$MODE-extra.json"
  step query-extra "$BIN" query-extra "$REPO/data/$P" "$S" $V $P "$R" || exit 1
fi
rm -rf "$S" "$S.ingest.json" "$S.extra.json"
log "DONE $V $P $MODE"
