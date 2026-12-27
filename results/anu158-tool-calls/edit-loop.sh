#!/bin/bash
# The time from an edit of the engine to a compiled test program, with `--release` and with `--profile edit`, in turn.
#   results/anu158-tool-calls/edit-loop.sh [edits] > results/anu158-tool-calls/edit-loop.txt
# Each edit changes the body of `Store::commit` (the file comes back at the end). Then the speed of the two programs:
# `model_seen` of the model test, on a RAM disk when scripts/ram.sh is there.
set -eu
cd "$(dirname "$0")/../.."
file=crates/core/src/store.rs; good=$(mktemp); out=$(mktemp); cp -p "$file" "$good"
trap 'cp -p "$good" "$file"; rm -f "$good" "$out"' EXIT
timed() {
  local name=$1 code=0; shift; /usr/bin/time -p "$@" > "$out" 2>&1 || code=$?
  echo "$name exit=$code $(grep -E '^(real|user|sys) ' "$out" | tr '\n' ' ')load=$(uptime | sed 's/.*averages*: //; s/[ ,].*//')"
}
build="cargo test -p magpiedb --test smoke --test model --no-run"
timed "first release" $build --release
timed "first edit-profile" $build --profile edit
for n in $(seq "${1:-3}"); do
  sed "s/pub fn commit(&self) -> Result<u64> {/& std::hint::black_box(${n}u32);/" "$good" > "$file"
  ! cmp -s "$good" "$file"
  timed "edit $n release" $build --release
  timed "edit $n edit-profile" $build --profile edit
done
ram=; [ ! -x scripts/ram.sh ] || ram=scripts/ram.sh
for n in 1 2; do for p in release edit; do
  timed "run $n model_seen $p" $ram cargo test -p magpiedb --profile $p --test model model_seen
done; done
