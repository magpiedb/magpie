#!/bin/bash
# The same six planted bugs with scripts/plant.py, and with a copy of it that builds as `--release` does (rustc keeps no
# work), on one Linux machine. In a clean checkout: results/compute-2026-12-27/plant-script/measure.sh > out.txt
# `T <what> <wall s> <user s> <system s> <max RSS KB>` is GNU time around the whole command: with the first build, which
# makes every dependency.
set -euo pipefail
cd "$(dirname "$0")/../../.."
export CARGO_TERM_COLOR=never
echo "$(uname -srm), $(nproc) CPUs, $(rustc --version), commit $(git rev-parse --short HEAD)"
python3 scripts/plant.py --self-test
sed 's/"CARGO_PROFILE_RELEASE_INCREMENTAL": "true"/"CARGO_PROFILE_RELEASE_INCREMENTAL": "false"/; s|target/plant"|target/plain"|' scripts/plant.py > scripts/plain.py
! cmp -s scripts/plant.py scripts/plain.py
git worktree add -q --detach /tmp/scratch HEAD
for s in plain plant; do
  /usr/bin/time -f "T $s %e %U %S %M" python3 scripts/$s.py /tmp/scratch results/compute-2026-12-27/plant-script/bugs.py /tmp/$s.jsonl 2>&1
  echo "target/$s: $(du -sm /tmp/scratch/target/$s | cut -f1) MB, of them kept work: $(du -sm /tmp/scratch/target/$s/release/incremental | cut -f1) MB"
done
rm scripts/plain.py
git -C /tmp/scratch status --porcelain
