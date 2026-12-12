#!/bin/bash
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=9
B=$HOME/magpie-work-notes/2026-12-13/bisect; AB=$HOME/magpie-work-notes/2026-12-13/ab; cd /tmp/mg-142
mkdir -p $B/bin; cp $AB/base/target/release/magpie-bench $B/bin/base; cp $AB/new/target/release/magpie-bench $B/bin/new
git worktree add -q --detach $B/wt v0.1.0
while read -r n c; do (cd $B/wt && git checkout -q --detach $c && git log --oneline -1 | cut -c1-90 && nice -n 5 cargo build --release -p magpie-bench 2>&1 | tail -1 && cp target/release/magpie-bench $B/bin/$n) || echo "FAILED $n"; done < $B/points.txt
ls -la $B/bin; echo "prep done"
