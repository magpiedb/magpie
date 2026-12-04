#!/usr/bin/env bash
# usage: bench/chdb/run.sh <dev|small|heavy> [textindex[-zstd3][-fsync][-frozen]]   (chdb pin: requirements.txt)
set -euo pipefail
cd "$(dirname "$0")"
HERE=$PWD
P=${1:?profile}; V=${2:-textindex}
if [ ! -x .venv/bin/python ]; then uv venv .venv && uv pip install --python .venv/bin/python -r requirements.txt; fi
. "$HERE/../lane.sh"
fair_root_start "$HERE"   # a fresh run root (mktemp); its EXIT trap deletes it, and only it (bench/lane.sh)
mkdir "$FAIR_STORE"
.venv/bin/python run.py ingest "$P" "$V"
fair_rest "$HERE"   # the disk at rest: measured by another process once the load process has exited
# new process for the queries
.venv/bin/python run.py query "$P" "$V"
