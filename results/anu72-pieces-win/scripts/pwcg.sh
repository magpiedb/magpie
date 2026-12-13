# instructions by function: a prefix of each set, pieces off and on
set -e
export DATA=/work/wt/t3-4d5eea32-84423c196bb2ae74-e9bf85cc/src/data
export CARGO_PROFILE_RELEASE_DEBUG=1 VALGRIND_LIB=/tmp/vg/usr/libexec/valgrind
cargo build --release -p magpie-bench --target-dir target/prof 2>&1 | tail -1
B=$PWD/target/prof/release/magpie-bench
one() { # set lines on
  local w=/tmp/cg/$1-$3; rm -rf $w; mkdir -p $w/d
  head -n $2 $DATA/$1/spans.ndjson > $w/d/spans.ndjson
  MAGPIE_BENCH_PIECES=$3 taskset -c $4 /tmp/vg/usr/bin/valgrind --tool=callgrind --callgrind-out-file=$w/cg.out $B ingest $w/d $w/s zstd9-b1048576 >/dev/null 2>$w/err || { tail -5 $w/err; exit 1; }
  rm -rf $w/s
}
k=0
for spec in ${SPECS:-real-lmcache:1500 small:8000 heavy:1500 real-wildchat:8000 real-swe-smith:1500 real-lmcache-new:1500 real-swe-smith-full-history:800}; do
  for on in ${ON:-0 1}; do one ${spec%:*} ${spec#*:} $on $((32+k*2))-$((33+k*2)) & k=$((k+1)); done
done
wait
for spec in ${SPECS:-real-lmcache:1500 small:8000 heavy:1500 real-wildchat:8000 real-swe-smith:1500 real-lmcache-new:1500 real-swe-smith-full-history:800}; do
  s=${spec%:*}
  echo "TOTAL $s $(wc -c < /tmp/cg/$s-1/d/spans.ndjson 2>/dev/null) $(for on in ${ON:-0 1}; do grep -h '^summary:\|^totals:' /tmp/cg/$s-$on/cg.out | head -1 | tr '\n' ' '; done)"
done
