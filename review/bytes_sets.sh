#!/bin/bash
# After review/bytes.sh <scratch>: 12 runs of each build (pieces on). Are the lists of files (every file, SHA-256) of
# the two builds from one set? And is every file outside traces/ the same in all runs?
set -u
w=${1:?the scratch folder of bytes.sh}; run=$(mktemp -d -p "$w" sets.XXXXXX)
eval "$(sed -n '/^list() {/,/^}/p' "$(dirname "$0")/bytes.sh")"
for i in $(seq 12); do for who in base new; do
  "$w/target-$who/release/examples/bytes_input" "$run/s-$who-$i" on one; list "$run/s-$who-$i" > "$run/$who-$i.txt"
  grep -v '^traces/' "$run/$who-$i.txt" | sha256sum | cut -c1-12 >> "$run/spans-$who"; sha256sum < "$run/$who-$i.txt" | cut -c1-12 >> "$run/all-$who"
done; done
for f in spans all; do echo "$f: base $(sort -u "$run/$f-base" | wc -l) different lists, branch $(sort -u "$run/$f-new" | wc -l), in both $(comm -12 <(sort -u "$run/$f-base") <(sort -u "$run/$f-new") | wc -l)"; done
