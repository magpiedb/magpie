#!/usr/bin/env bash
# usage: bench/sqlite/run.sh <dev|small|heavy> [fts5-os|fts5-disk|fts5c0-os|fts5c0-disk]   (exit 1 on a wrong answer)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts5-os}
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/../lane.sh"
fair_root_start "$HERE"   # a fresh run root (mktemp); its EXIT trap deletes it, and only it (bench/lane.sh)
mkdir "$FAIR_STORE"
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
fair_rest "$HERE"   # the disk at rest: measured by another process once the load process has exited
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # new process for queries
