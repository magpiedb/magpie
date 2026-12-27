#!/bin/bash
# The cold sequence of common commands before and after, on one Linux machine. In a clean checkout with the history:
#   results/compute-2026-12-27/one-feature-set/measure.sh "<name>=<commit> <name>=<commit> ..." > out.txt
# `T <version> [<command>] <wall s> <user s> <system s> <max RSS KB>` is GNU time; behind it: how many crates the
# command compiled, and how often our Tantivy, the engine and magpie-s3.
#   .../measure.sh packages > out.txt    the packages of a release, and the tests of magpie-s3 with the new feature
set -euo pipefail
cd "$(dirname "$0")/../../.."
export CARGO_TERM_COLOR=never
echo "$(uname -srm), $(nproc) CPUs, $(rustc --version), $(cargo --version)"
if [ "$1" = packages ]; then
  echo "commit $(git rev-parse --short HEAD)"
  cargo publish --dry-run -p magpiedb-tantivy -p magpiedb 2>&1 | grep -v 'Compiling\|Download'
  .github/package-check.sh
  .github/release-check.sh --manifests
  uvx "maturin>=1.9.4,<2" sdist --manifest-path bindings/python/Cargo.toml --out /tmp/sdist 2>&1 | tail -1
  mkdir /tmp/x && tar xzf /tmp/sdist/*.tar.gz -C /tmp/x && find /tmp/x -name Cargo.toml
  uv venv -q /tmp/venv && VIRTUAL_ENV=/tmp/venv uv pip install --no-cache /tmp/sdist/*.tar.gz 2>&1 | tail -2
  /tmp/venv/bin/python -I bindings/python/scripts/smoke.py
  cargo test --release --locked -p magpie-s3 -p magpie-s3-fault 2>&1 | grep 'Running\|^test result'
  exit
fi
tool=$(mktemp -d); cp results/compute-2026-12-27/one-feature-set/units.py "$tool/"
for v in $1; do
  name=${v%%=*}
  git checkout -q "${v#*=}"
  cargo fetch -q --locked 2>/dev/null
  echo "== $name ($(git log -1 --format='%h %s'))"
  python3 "$tool/units.py" .
  rm -rf target
  for c in "test --no-run -p magpiedb" "test --no-run -p magpie-server" "build -p magpie-server" "test --no-run -p magpie-s3" "build -p magpie-stress"; do
    # shellcheck disable=SC2086 # a list of arguments
    /usr/bin/time -o /tmp/t -f "%e %U %S %M" cargo ${c%% *} --release --locked ${c#* } > /tmp/out 2>&1 || { tail -50 /tmp/out; exit 1; }
    n() { grep -c "Compiling $1" /tmp/out || true; }
    echo "T $name [$c] $(cat /tmp/t) | compiled $(n ''), tantivy $(n 'magpiedb-tantivy v'), engine $(n 'magpiedb v'), s3 $(n 'magpie-s3 v')"
  done
  echo "SIZE $name target $(du -sm target | cut -f1) MB"
done
