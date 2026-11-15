#!/bin/sh
# usage: bench/lancedb/run.sh <dev|small|heavy> [default]
set -eu
cd "$(dirname "$0")"
P=${1:?profile}; V=${2:-default}
node run.mjs ingest "$P" "$V"
# new process for the queries
node run.mjs query "$P" "$V"
