#!/usr/bin/env bash
# The cases and the shuffles of "why?" (ANU-135, F-W-1). No timed numbers: many questions run side by side.
# usage: cases.sh <target/release> <dir with one folder per set: store/ and groups/*.tsv> <out dir>
set -u
export B=$1 S=$2 O=$3; mkdir -p "$O/c" "$O/s"
ask() { # each count of the answer is counted again by the slow reader of the example (--check)
  local f=""; [ "$2" = natural ] && f=--no-text
  "$B/examples/why" --store "$S/$1/store" --groups "$S/$1/groups/$2.tsv" --max-runs 5000 --time-ms 60000 --threads 6 --check $f > "$O/c/$1-$2.json" 2> "$O/c/$1-$2.err" && echo "case $1/$2 ok" || echo "case $1/$2 FAILED"
}
shuffle() { "$B/examples/why" --store "$S/$1/store" --groups "$S/$1/groups/word.tsv" --max-runs 5000 --time-ms 60000 --threads 4 --shuffles 40 --seed "$2" > "$O/s/$1-$2.txt" 2>&1; echo "shuffles $1 seed $2: $(tail -1 "$O/s/$1-$2.txt")"; }
export -f ask shuffle
for x in judge wildchat swe; do for g in "$S/$x"/groups/*.tsv; do n=$(basename "$g" .tsv); case $n in shuffle*) ;; *) echo "$x $n" ;; esac; done; done | xargs -P 8 -L 1 bash -c 'ask $0 $1'
for k in 1 2 3 4 5 6; do echo "judge 10$k"; echo "wildchat 20$k"; echo "swe 30$k"; done | xargs -P 8 -L 1 bash -c 'shuffle $0 $1'
python3 "$(dirname "$0")/table.py" "$O/c" > "$O/cases.jsonl"
