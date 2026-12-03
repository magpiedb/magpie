#!/usr/bin/env bash
# usage: bench/sqlite/run.sh <dev|small|heavy> [fts5-os|fts5-disk|fts5c0-os|fts5c0-disk]   (exit 1 on a wrong answer)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts5-os}
HERE=$(cd "$(dirname "$0")" && pwd)
# Ownership first (bench/fair-store.mjs): the store is checked, then emptied; a store of another live run is refused (exit 3).
STORE=$(FAIR_STORE_PID=$$ node "$HERE/../fair-store.mjs" acquire "$HERE" "$PROFILE" "$VARIANT") || exit $?
export FAIR_STORE="$STORE"
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # new process for queries
