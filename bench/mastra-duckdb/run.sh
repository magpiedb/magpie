#!/bin/sh
# usage: bench/mastra-duckdb/run.sh <profile> [variant]   (the only variant is "api")
# Ingest and query run in two separate processes, so every query starts cold.
set -e
cd "$(dirname "$0")"
node run.mjs ingest "${1:-dev}"
node run.mjs query "${1:-dev}"
