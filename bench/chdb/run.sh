#!/bin/sh
# usage: bench/chdb/run.sh <dev|small|heavy> [textindex[-zstd3][-fsync][-frozen]]   (chdb pin: requirements.txt)
set -eu
cd "$(dirname "$0")"
P=${1:?profile}; V=${2:-textindex}
# Ownership first (bench/fair-store.mjs): the store is checked, then emptied; a store of another live run is refused (exit 3).
STORE=$(FAIR_STORE_PID=$$ node "$PWD/../fair-store.mjs" acquire "$PWD" "$P" "$V") || exit $?
export FAIR_STORE="$STORE"
if [ ! -x .venv/bin/python ]; then uv venv .venv && uv pip install --python .venv/bin/python -r requirements.txt; fi
.venv/bin/python run.py ingest "$P" "$V"
# new process for the queries
.venv/bin/python run.py query "$P" "$V"
