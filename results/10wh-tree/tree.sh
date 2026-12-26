#!/bin/bash
# bash tree.sh <old tree or built viewer folder> <new ...>: the span tree of the viewer, before and after.
# A tree is a checkout (its crates/server/viewer is used). The API is $SERVER (default: target/release/magpie-server) on a new store.
# BIG=1 adds 10,000 and 50,000 spans (some minutes more).
H=$(cd "$(dirname "$0")" && pwd); W=$(mktemp -d); PIDS=
trap 'kill $PIDS 2>/dev/null; wait 2>/dev/null; rm -rf "$W"' EXIT
${SERVER:-target/release/magpie-server} --dir $W/store --http-addr 127.0.0.1:0 --grpc-addr 127.0.0.1:0 > $W/srv.log 2>&1 & PIDS=$!
for i in $(seq 100); do sleep .1; P=$(grep -o 'http://127.0.0.1:[0-9]*' $W/srv.log | head -1); [ -n "$P" ] && curl -sf $P/healthz >/dev/null && break; done
node $H/gen.mjs $P >/dev/null; sleep 3; k=0
for d in "$1" "$2"; do k=$((k+1)); [ -d "$d/crates/server/viewer" ] && d=$d/crates/server/viewer
 node $H/serve.mjs "$d" $P > $W/$k.url & PIDS="$PIDS $!"; done; sleep 1
run(){ for k in 1 2; do LABEL=$([ $k = 1 ] && echo old || echo new) BASE=$(cat $W/$k.url) node $H/counts.mjs $1 $2; done; }
run 2000 1; run 2000 6; [ -n "$BIG" ] && { run 100 1; run 500 1; run 10000 1; run 50000 1; }; exit 0
