#!/usr/bin/env bash
# usage: bench/sqlite/run.sh <dev|small|heavy> [fts5]
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts5}
HERE=$(cd "$(dirname "$0")" && pwd)
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # new process for queries
