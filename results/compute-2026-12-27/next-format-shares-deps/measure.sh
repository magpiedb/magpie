#!/bin/bash
# The builds with the test format, with their own build folder (before) and with the one of `target` (after), on one
# Linux machine. In a clean checkout: results/compute-2026-12-27/next-format-shares-deps/measure.sh cost|tests|node > out.txt
# cost: `T <what> <wall s> <user s> <system s> <max RSS KB>` is GNU time, with the count of compiled crates; the files
#       of target/release before and after; the tests of the test format in the shared folder.
# tests: the tests of the test format pass in the shared folder as in their own.
# node: what happens to the library of the Node package.
set -euo pipefail
cd "$(dirname "$0")/../../.."
[ -n "${CI:-}" ] || { echo "only on a GitHub machine: it changes crates/ and takes the change back with git checkout"; exit 1; }
echo "$(uname -srm), $(nproc) CPUs, $(rustc --version), $(cargo --version), commit $(git rev-parse --short HEAD)"
X=target/test-feature-test-next-format
MARK='magpiedb-built-with-test-feature:test-next-format'
t() { local what=$1; shift; /usr/bin/time -o /tmp/t -f "%e %U %S %M" "$@" >/tmp/out 2>&1 || { tail -60 /tmp/out; echo "FAILED: $what"; exit 1; }; echo "T $what $(cat /tmp/t) | compiled $(grep -c Compiling /tmp/out || true)"; }
nf() { # <name> [VAR=value]
  local n=$1; shift
  t "$n: core tests" env "$@" cargo test --release --locked -p magpiedb --features test-next-format --target-dir $X --test fixtures --test fixtures_more --test upgrade --no-run
  t "$n: server build" env "$@" cargo build --release --locked -p magpie-server --features magpiedb/test-next-format --target-dir $X
  t "$n: server test" env "$@" cargo test --release --locked -p magpie-server --features magpiedb/test-next-format --target-dir $X --test upgrade --no-run
  t "$n: stress" env "$@" cargo build --release --locked -p magpie-stress --features magpiedb/test-next-format --target-dir $X
}
finals() { find target/release -maxdepth 1 -type f ! -name '.cargo-lock' -exec sha256sum {} + | sort -k2; }
marks() { for f in "$@"; do echo "$f: test format: $(LC_ALL=C grep -a -c "$MARK" "$f" || true) lines"; done; }
case $1 in
  cost)
    # What a developer has in `target` before.
    t "normal: core tests" cargo test --release --locked -p magpiedb --test fixtures --test fixtures_more --test upgrade --no-run
    t "normal: server test" cargo test --release --locked -p magpie-server --test upgrade --no-run
    t "normal: server build" cargo build --release --locked -p magpie-server
    t "normal: stress" cargo build --release --locked -p magpie-stress
    finals | tee /tmp/before; du -sm target
    nf "own folder"
    du -sm target; rm -rf $X
    nf "shared folder" CARGO_BUILD_BUILD_DIR=target
    du -sm target
    finals > /tmp/after; cmp /tmp/before /tmp/after && echo "target/release: the same files with the same bytes"
    marks target/release/magpie-server target/release/magpie-stress $X/release/magpie-server $X/release/magpie-stress
    echo "the normal builds again: nothing to do, the same files"
    t "normal again: server build" cargo build --release --locked -p magpie-server
    t "normal again: stress" cargo build --release --locked -p magpie-stress
    finals > /tmp/after; cmp /tmp/before /tmp/after && echo "target/release: the same files with the same bytes"
    echo "a changed line of the engine, the test format first, then the normal build"
    sed -i 's/^    pub fn span_count(&self) -> u64 {$/&\n        std::hint::black_box(1u32);/' crates/core/src/store.rs; git diff --shortstat
    nf "after a change, shared folder" CARGO_BUILD_BUILD_DIR=target
    t "after a change: normal server build" cargo build --release --locked -p magpie-server
    marks target/release/magpie-server $X/release/magpie-server
    git checkout -q -- crates; cargo build --release --locked -p magpie-server -p magpie-stress >/dev/null 2>&1; cargo build --release --locked -p magpie-server >/dev/null 2>&1
    marks target/release/magpie-server ;;
  tests) # the tests of the test format in the shared folder and, for the server, in a folder of its own too
    run() { # <name> [VAR=value]
      local n=$1; shift
      env "$@" cargo test --release --locked -p magpie-server --features magpiedb/test-next-format --target-dir $X --test upgrade -- --test-threads=2 --show-output > /tmp/out 2>&1 || true
      echo "server, $n: $(grep '^test result' /tmp/out) SKIPPED: $(grep -c SKIPPED /tmp/out || true)"
      sed -n '/^failures:/,$p' /tmp/out | head -60
    }
    for n in 1 2; do run "shared folder, run $n" CARGO_BUILD_BUILD_DIR=target; done
    CARGO_BUILD_BUILD_DIR=target cargo test --release --locked -p magpiedb --features test-next-format --target-dir $X --test fixtures --test fixtures_more --test upgrade -- --test-threads=4 2>&1 | grep 'Running\|^test result'
    rm -rf $X
    for n in 1 2; do run "own folder, run $n"; done ;;
  node)
    lib=target/release/libmagpie_node.so
    cargo build --release --locked -p magpie-node 2>&1 | tail -1; marks $lib
    CARGO_BUILD_BUILD_DIR=target cargo build --release --locked -p magpie-node --features magpiedb/test-next-format --target-dir $X 2>&1 | tail -1
    # cargo up to 1.99 has one folder `deps`, a later one a folder for each unit.
    mapfile -t libs < <(find target/release -mindepth 2 -name 'libmagpie_node*.so'); marks "$lib" "${libs[@]}"
    echo "the normal build again:"; cargo build --release --locked -p magpie-node 2>&1 | tail -1; marks $lib
    .github/release-check.sh $lib || true ;;
esac
