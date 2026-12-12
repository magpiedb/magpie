#!/bin/zsh
# Every build of the check, one after another, in ONE slot.
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_TARGET_DIR=/tmp/rel-bar-t CARGO_BUILD_JOBS=6
L=~/magpie-work-notes/2026-12-12/release-bar
step() { local n=$1; shift; [ $(date +%H%M) -ge 1925 ] && { echo "$n skipped: late" >> $L/build.status; return; }; "$@" > $L/build-$n.log 2>&1; local rc=$?; echo "$(date +%T) $n exit $rc" >> $L/build.status; }
cd ${REPO:?the folder of this repo}
step new-server nice cargo build --release -p magpie-server
step rs-new nice cargo build --release --manifest-path /tmp/rel-bar/rsnew/Cargo.toml
step node-new nice zsh -c 'cd bindings/node && npm ci && npm run build'
step py-new nice zsh -c 'cd bindings/python && uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" && .venv/bin/maturin develop --release --uv'
CARGO_TARGET_DIR=/tmp/rel-bar-t010 step rs-010 nice cargo build --release --manifest-path /tmp/rel-bar/rs010/Cargo.toml
step test-fixture nice cargo test --release -p magpiedb --test release_0_1_0 --test fixtures -- --test-threads=2
step crate-example nice cargo build --release -p magpiedb --examples
step rust-door zsh /tmp/rel-bar/scripts/rust-door.sh
step plant nice zsh /tmp/rel-bar/scripts/plant.sh
step linux-new zsh /tmp/rel-bar/scripts/linux-new.sh
