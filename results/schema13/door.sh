#!/bin/zsh
# F80 (D282): the door both ways, with real stores and real binaries, on a copy of each store.
#   door.sh <schema-12 store> <schema-13 store>
# The schema-12 store: testdata/stores/v12-clean of main at b001f2a. The schema-13 store: testdata/stores/v13-clean.
# Binaries: $TMPD/base (main at b001f2a, schema 12) and $TMPD/s13 (this branch), as results/schema13/run.sh has them.
# Each build opens the store of the OTHER schema twice: read-only (`disk::parts` of the lib test binary, a read-only
# `Store::open`) and as a writer (`magpie-bench extra data/dev`, a writer `Store::open`). Both must fail, name both
# numbers, and change no byte of the folder (sha256 of every file before and after). Exit 1 otherwise.
set -u
cd "$(dirname "$0")/../.."
REPO=$PWD
TMPD=${TMPD:-/tmp/s13}
OLD=$1; NEW=$2; rc=0
sums() { (cd "$1" && find . -type f -print0 | sort -z | xargs -0 shasum -a 256) }
try() { # <build> <store> <its number> <the build's number>
  local B=$1 SRC=$2 N=$3 R=$4 D=$TMPD/door/copy
  rm -rf "$D"; cp -R "$SRC" "$D"; local before=$(sums "$D")
  local ro=$(DISK_STORE=$D "$TMPD/$B/magpiedb-tests" disk::parts --ignored --exact 2>&1)
  local w=$("$TMPD/$B/magpie-bench" extra "$REPO/data/dev" "$D" zstd9-b1048576 2>&1; echo "exit=$?")
  local after=$(sums "$D")
  local want="format version $N, and this build of magpiedb reads format version $R"
  for what in ro w; do
    local out=${(P)what}
    if [[ $out == *"$want"* ]]; then echo "OK   $B opens schema $N ($what): refused: $want"; else echo "FAIL $B opens schema $N ($what): $out" | head -5; rc=1; fi
  done
  if [[ $before == $after ]]; then echo "OK   $B: no byte of the schema-$N store changed ($(echo $before | wc -l | tr -d ' ') files)"; else echo "FAIL $B changed the store"; rc=1; fi
  rm -rf "$D"
}
mkdir -p "$TMPD/door"
try s13 "$OLD" 12 13
try base "$NEW" 13 12
exit $rc
