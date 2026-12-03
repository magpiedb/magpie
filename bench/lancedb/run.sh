#!/bin/sh
# usage: bench/lancedb/run.sh <dev|small|heavy> [default]
set -eu
cd "$(dirname "$0")"
P=${1:?profile}; V=${2:-default}
# Ownership first (bench/fair-store.mjs): the store is checked, then emptied; a store of another live run is refused (exit 3).
STORE=$(FAIR_STORE_PID=$$ node "$PWD/../fair-store.mjs" acquire "$PWD" "$P" "$V") || exit $?
export FAIR_STORE="$STORE"
node run.mjs ingest "$P" "$V"
# new process for the queries
node run.mjs query "$P" "$V"
