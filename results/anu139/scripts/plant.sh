# Three bugs planted in the engine, one at a time, in a scratch copy: tests/release_0_1_0.rs must fail on each, and pass with none.
R=${REPO:?the folder of this repo}; W=/tmp/rel-bar/plant; mkdir $W
cd $R; cp -c -R Cargo.toml Cargo.lock testdata $W/; mkdir $W/bindings $W/bindings/node $W/bindings/python; cp -c -R crates stress $W/; mkdir $W/bench
(cd $R && tar cf - --exclude node_modules --exclude .venv --exclude '*.node' --exclude target --exclude data bindings bench) | (cd $W && tar xf -)
cp -c -R /tmp/rel-bar-t /tmp/rel-bar-plant-t; export CARGO_TARGET_DIR=/tmp/rel-bar-plant-t; cd $W
S=crates/core/src
try() { # <name> <file> <old> <new>
  [ $(date +%H%M) -ge 1910 ] && { echo "$1 skipped: late"; return; }
  if [ -n "$2" ]; then cp $S/$2 $W/keep.rs; python3 -c 'import sys; p,a,b=sys.argv[1:]; s=open(p).read(); assert s.count(a)==1,(a,s.count(a)); open(p,"w").write(s.replace(a,b))' $S/$2 "$3" "$4" || { echo "$1: not planted"; return; }; fi
  cargo test --release -p magpiedb --test release_0_1_0 > plant-$1.log 2>&1; local rc=$?
  echo "$(date +%T) $1: cargo test exit $rc; $(grep -E '^test result|answers are not those|error\[' plant-$1.log | head -3 | tr '\n' ' ' | cut -c1-260)"
  [ -n "$2" ] && cp $W/keep.rs $S/$2
}
try replay-loses-a-write store.rs 'if seq <= w.committed_seq {
                    continue; // the record of a drop' 'if seq <= w.committed_seq + 1 {
                    continue; // the record of a drop'
try a-dash-is-a-letter tokenizer.rs 'if !b.is_ascii_alphanumeric() {' "if !(b.is_ascii_alphanumeric() || b == b'-') {"
try a-percentile-is-off-by-one score_agg.rs 'acc.values[rank(*p, n) as usize - 1]' 'acc.values[(rank(*p, n) as usize).saturating_sub(2)]'
try no-bug
