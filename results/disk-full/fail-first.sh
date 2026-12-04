#!/bin/sh
# F-FULL. The tests of crates/server/tests/disk_full.rs that use no new flag (the steps of the user review, a
# delete on a full disk, and a kill on a disk that is nearly full), on the code BEFORE the fix: crates/core/src, crates/server/src and bindings of 22e20b3 in
# a SCRATCH worktree of this branch (never in a checkout that somebody works in). It puts the files back at the end.
# Usage: fail-first.sh <scratch worktree of this branch, clean> <out file>     (one heavy job: start it through the slot wrapper)
set -u
W=$1
OUT=$2
BASE=22e20b3
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
cd "$W" || exit 2
test -z "$(git status --porcelain)" || { echo "the scratch worktree is not clean"; exit 2; }
git checkout -q "$BASE" -- crates/core/src crates/server/src bindings || exit 2
nice -n 15 cargo test --release -p magpie-server --test disk_full -- --test-threads=1 a_full_disk_refuses a_server_starts_on_a_full_disk a_delete_and_a_purge a_server_killed_while >"$OUT.raw" 2>&1
rc=$?
{ echo "crates/server/tests/disk_full.rs (the four tests with no new flag) on crates/core/src, crates/server/src and bindings of $BASE:"
  grep -E '^(running|test |thread |test result|error: test failed)|refused|free again|did not start|on the full disk' "$OUT.raw" | sed "s#$HOME#~#g; s#/private/var/folders/[^ ]*/mnt#<mnt>#g; s#/var/folders/[^ ]*/mnt#<mnt>#g" | cut -c1-700
  echo "exit status of cargo: $rc"; } >"$OUT"
rm -f "$OUT.raw"
git checkout -q HEAD -- crates/core/src crates/server/src bindings || exit 2
test -z "$(git status --porcelain)" || { echo "the scratch worktree was not put back"; exit 2; }
echo "the tests on the code of $BASE: exit $rc (101: tests failed)"
