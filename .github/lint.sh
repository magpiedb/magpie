#!/bin/sh
# The lint gate (the CI job `lint`): clippy on every crate of the workspace but our copy of Tantivy. It fails on
#   - a warning of the compiler, and
#   - a finding of the clippy groups `correctness` and `suspicious`: code that can be a bug.
# Not in the gate: the groups `style`, `complexity` and `perf` (about 650 findings on 2027-01-02, all of them taste), and
# the two lints about `drop(x)` of a value with nothing to free: our tests write that for "I do not use the answer".
#
#   .github/lint.sh     about a minute on a laptop, debug profile; more arguments go to cargo (`--target-dir ...`)
set -eu
cd "$(dirname "$0")/.."
exec cargo clippy --workspace --exclude magpiedb-tantivy --no-deps --all-targets --locked "$@" -- \
  -D warnings \
  -A clippy::style -A clippy::complexity -A clippy::perf \
  -A dropping_copy_types -A clippy::drop_non_drop
