#!/bin/zsh
# F71 (ANU-72): one load and its bytes. No times: the machine is busy; a quiet run times what wins.
#   load.sh <tag> <set> <off|on> [variant]
# Loads data/<set> with magpie-bench (variant: default zstd9-b1048576), then disk::parts right after the load into
# results/disk-nonrepeat/parts-<tag>-<set>-<mode>.json. The store stays in $TMPD/index/<tag>-<set>-<mode> for the next
# steps (recompress, docs); delete it after. BIN / LIB: other binaries (a scratch build of an experiment); the
# environment of the call goes to both (an experiment switch such as MAGPIE_EXP_NO_NORMS=1, see experiment.patch).
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/magpie-disk-nonrepeat}
BIN=${BIN:-$TMPD/magpie-bench}; LIB=${LIB:-$TMPD/magpiedb-tests}
TAG=$1; P=$2; MODE=$3; V=${4:-zstd9-b1048576}
S=$TMPD/index/$TAG-$P-$MODE
mkdir -p "$TMPD/index"; rm -rf "$S" "$S.ingest.json"
[ $MODE = on ] && export MAGPIE_BENCH_PIECES=1 || export MAGPIE_BENCH_PIECES=0
log() { echo "$(date +%T) $*" | tee -a "$TMPD/log.txt"; }
log "START $TAG $P $MODE $V"
"$BIN" ingest "$REPO/data/$P" "$S" $V > "$TMPD/$TAG-$P-$MODE-ingest.txt" 2>&1; rc=$?
log "ingest $TAG $P $MODE rc=$rc"
[ $rc = 0 ] || exit $rc
DISK_STORE=$S DISK_DATA=$REPO/data/$P/spans.ndjson DISK_OUT=$REPO/results/disk-nonrepeat/parts-$TAG-$P-$MODE.json "$LIB" disk::parts --ignored --exact > "$TMPD/$TAG-$P-$MODE-parts.txt" 2>&1; rc=$?
log "parts $TAG $P $MODE rc=$rc"
exit $rc
