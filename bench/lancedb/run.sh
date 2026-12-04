#!/usr/bin/env bash
# usage: bench/lancedb/run.sh <dev|small|heavy> [default]
set -euo pipefail
cd "$(dirname "$0")"
HERE=$PWD
P=${1:?profile}; V=${2:-default}
. "$HERE/../lane.sh"
fair_root_start "$HERE"   # a fresh run root (mktemp); its EXIT trap deletes it, and only it (bench/lane.sh)
mkdir "$FAIR_STORE"
node run.mjs ingest "$P" "$V"
fair_rest "$HERE"   # the disk at rest: measured by another process once the load process has exited
# new process for the queries
node run.mjs query "$P" "$V"
