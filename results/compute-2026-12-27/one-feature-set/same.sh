#!/bin/bash
# What is published or timed keeps its features. Usage: results/compute-2026-12-27/one-feature-set/same.sh > out.txt
# `cargo tree -e features` of each build, before (a worktree of the merge base) and after, on macOS and on Linux: every
# crate and every feature that is on, as a sorted list. magpie-stress changes on purpose.
set -euo pipefail
cd "$(dirname "$0")/../../.."
base=$(git merge-base HEAD origin/main); old=$(mktemp -d)/old
git worktree add -q --detach "$old" "$base"; trap 'git worktree remove --force "$old"' EXIT
echo "commit $(git rev-parse --short HEAD), base $(git rev-parse --short "$base"), $(cargo --version)"
for p in magpiedb magpie-server magpie-bench magpie-scale magpie-node magpie-python magpie-tenants magpie-proof magpie-stress; do
  for target in aarch64-apple-darwin x86_64-unknown-linux-gnu; do
    tree() { (cd "$1" && cargo tree --locked -p $p --target $target -e features,normal,build --prefix none | sed "s|$(pwd -P)|.|g; s| (\*)$||" | sort -u); }
    a=$(tree "$old"); b=$(tree .)
    if [ "$a" = "$b" ]; then echo "$p $target: the same $(echo "$a" | wc -l | tr -d ' ') lines"; else echo "$p $target: DIFFERENT, $(diff <(echo "$a") <(echo "$b") | grep -c '^[<>]') lines"; fi
  done
done
