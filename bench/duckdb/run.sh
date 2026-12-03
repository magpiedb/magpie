#!/usr/bin/env bash
# usage: bench/duckdb/run.sh <dev|small|heavy> [<scan|mastratext|fts>[-art][-full]]   (exit 1 on a wrong answer)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts-art}
HERE=$(cd "$(dirname "$0")" && pwd)
# Ownership first (bench/fair-store.mjs): the store is checked, then emptied; a store of another live run is refused (exit 3).
STORE=$(FAIR_STORE_PID=$$ node "$HERE/../fair-store.mjs" acquire "$HERE" "$PROFILE" "$VARIANT") || exit $?
export FAIR_STORE="$STORE"
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # new process for queries
