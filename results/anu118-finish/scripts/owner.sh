#!/bin/bash
# Point 9 as root: the test of who owns the files that an upgrade makes, with a server of another user; and the same test with
# the fix taken out (the new files stay root's). usage: owner.sh
. "$(dirname "$0")/lib.sh"
cd /mnt/nvme/src-new
T="cargo test --release -p magpie-server --features magpiedb/test-next-format --target-dir /mnt/nvme/target-owner --test upgrade -- belong --nocapture"
$T 2>&1 | grep -aE "ran as|SKIPPED|test result|panicked" -A1
sed -i 's|^    fn gets(&self, path: &Path) {|&\n        if true { return; }|' crates/core/src/store/upgrade.rs
$T 2>&1 | grep -aE "ran as|SKIPPED|test result|panicked|these belong" -A1 | cut -c1-400
git checkout -q crates/core/src/store/upgrade.rs
echo OWNER DONE
