#!/bin/sh
# F-D322. Two proofs, in a SCRATCH worktree of this branch (never in a checkout that somebody works in):
#  1. The tests of crates/core/tests/refused_delete.rs that use the real word limit and the public calls only (the
#     part of the file above the line "the test switch") run on the engine of `main` at 40d2831: which of them fail.
#  2. The store that the build of `main` leaves after the bug (a delete by filter in the tail of its log whose query
#     is refused): `main` cannot open it, the build of this branch opens it.
# Usage: fail-first.sh <scratch worktree of this branch, clean> <out dir>
# It changes crates/core/src and the test file in the scratch worktree and puts them back at the end.
set -u
W=$1
OUT=$2
BASE=40d2831
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
cd "$W" || exit 2
test -z "$(git status --porcelain)" || { echo "the scratch worktree is not clean"; exit 2; }
STORES=$(mktemp -d) || exit 2
T=crates/core/tests/refused_delete.rs
run() { # <name> <args of cargo test after `--test refused_delete`>: the output and the status go to $OUT/<name>.txt
    name=$1
    shift
    nice -n 15 cargo test --release -p magpiedb --test refused_delete "$@" >"$OUT/$name.raw" 2>&1
    rc=$?
    { grep -E '^(running|test |failures:|---- |thread |a write after|  left:| right:|.*panicked|test result|error: test failed|the delete:|commits before)' "$OUT/$name.raw" | sed "s#$HOME#~#g; s#$STORES#<stores>#g" | cut -c1-900; echo "exit status of cargo: $rc"; } >"$OUT/$name.txt"
    rm -f "$OUT/$name.raw"
    return $rc
}

# The engine of main, the test file of this branch without the tests of the test switch.
git checkout -q "$BASE" -- crates/core/src || exit 2
python3 - "$T" <<'EOF'
import sys
p = sys.argv[1]
s = open(p).read()
at = s.index("// ------------------------------------------------------------------------------------------- the test switch")
open(p, "w").write(s[:at])
EOF
run on-main-the-tests -- --test-threads=2
echo "1. the tests on the engine of $BASE: exit $? (101: tests failed)"
REFUSED_DELETE_MAKE="$STORES/left-by-main" run on-main-leave-the-store leave_the_store_of_the_bug -- --ignored --nocapture --test-threads=1
echo "2a. the build of $BASE made the store: exit $?"
cp -R "$STORES/left-by-main" "$STORES/for-main"
cp -R "$STORES/left-by-main" "$STORES/for-this-branch"
REFUSED_DELETE_STORE="$STORES/for-main" run on-main-open-the-store a_store_of_another_build_with_such_a_record_opens -- --ignored --nocapture --test-threads=1
echo "2b. the build of $BASE opens its own store: exit $? (101: it does not open)"

# The engine and the tests of this branch.
git checkout -q HEAD -- crates/core/src "$T" || exit 2
test -z "$(git status --porcelain)" || { echo "the scratch worktree was not put back"; exit 2; }
REFUSED_DELETE_STORE="$STORES/for-this-branch" run this-branch-open-the-store a_store_of_another_build_with_such_a_record_opens -- --ignored --nocapture --test-threads=1
rc=$?
echo "2c. the build of this branch opens the store of $BASE: exit $rc (0: it opens)"
rm -rf "$STORES"
exit $rc
