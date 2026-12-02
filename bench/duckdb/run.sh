#!/usr/bin/env bash
# usage: bench/duckdb/run.sh <dev|small|heavy> [<scan|mastratext|fts>[-art][-full]]   (exit 1 on a wrong answer)
set -euo pipefail
PROFILE=${1:?profile}; VARIANT=${2:-fts-art}
HERE=$(cd "$(dirname "$0")" && pwd)
node "$HERE/run.mjs" ingest "$PROFILE" "$VARIANT"
node "$HERE/run.mjs" query "$PROFILE" "$VARIANT"   # new process for queries
