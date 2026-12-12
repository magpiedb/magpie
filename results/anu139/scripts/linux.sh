# The new server as a Linux release build: the 0.2.0 way of a new user (install.sh with a local archive, demo, doctor), then stores of 0.1.0 asked on Linux, and a store that 0.1.0 writes on Linux.
set -u; R=$PWD; W=/tmp/linux; rm -rf $W; mkdir -p $W/www/v0.2.0 $W/home; tar -xzf relbar-send/pack.tgz -C $W 2>/dev/null
cargo build --release --locked -p magpie-server 2>&1 | tail -1; B=${CARGO_TARGET_DIR:-target}/release/magpie-server; B=$(realpath $B); $B --version; uname -srm; getconf GNU_LIBC_VERSION
n=magpie-server-0.2.0-linux-arm64; mkdir $W/$n; cp $B $W/$n/; tar -czf $W/www/v0.2.0/$n.tar.gz -C $W $n; (cd $W/www/v0.2.0 && sha256sum $n.tar.gz > SHA256SUMS)
echo "== a new user: install, demo, doctor"; s=$(date +%s)
env -i HOME=$W/home PATH=/usr/bin:/bin MAGPIE_VERSION=0.2.0 MAGPIE_DOWNLOAD_URL=file://$W/www sh scripts/install.sh; echo "install exit $?, $(( $(date +%s) - s )) s"
(cd $W/home; env -i HOME=$W/home PATH=/usr/bin:/bin $W/home/.local/bin/magpie-server demo --http-addr 127.0.0.1:24718 --grpc-addr 127.0.0.1:24717 > $W/demo.log 2>&1 & echo $! > $W/demo.pid)
for i in $(seq 60); do curl -s -o /dev/null http://127.0.0.1:24718/healthz && break; sleep .5; done; echo "demo is up after $(( $(date +%s) - s )) s"; head -4 $W/demo.log
$W/home/.local/bin/magpie-server doctor --url http://127.0.0.1:24718; echo "doctor exit $?"; curl -s -o /dev/null -w 'viewer %{http_code}\n' http://127.0.0.1:24718/; kill $(cat $W/demo.pid)
cd $W; F="--mask data/mask.json --prices data/prices.json --durability os"; export BRIEF=1
ask() { P=$(bash scripts/srv.sh $1 $W/$2.log 24711 --dir $3 $F $5); python3 -I scripts/drv_http.py http://127.0.0.1:24711 - $4 $W/$2.jsonl; echo "$2: asked, exit $?"; kill $P; while kill -0 $P 2>/dev/null; do sleep .1; done; }
echo "== the store that 0.1.0 made on macOS, the new server on Linux"
cp -R stores/srv010 s1; ask $B mac-store s1 data/queries.jsonl ""; python3 -I scripts/cmp.py data/queries.jsonl ans/srv-q010.jsonl mac-store.jsonl --http
ask $B mac-store-pieces s1 data/queries.jsonl --pieces; python3 -I scripts/cmp.py data/queries.jsonl ans/srv-q010.jsonl mac-store-pieces.jsonl --http
echo "== 0.1.0 and the new server, both on Linux"
tar -xzf magpie-server-0.1.0-linux-arm64.tar.gz; O=$W/magpie-server-0.1.0-linux-arm64/magpie-server; $O --version
ask $O old-writes s2 data/otlp.jsonl ""; ask $O old-answers s2 data/queries.jsonl ""; cp -R s2 s3
ask $B new-answers s3 data/queries.jsonl ""; python3 -I scripts/cmp.py data/queries.jsonl old-answers.jsonl new-answers.jsonl --http
echo "== more writes by the new server, and the way back"
ask $B new-writes s3 data/more-otlp.jsonl --no-builtin-prices; ask $B new-more s3 data/more-queries.jsonl ""; ask $O back s3 data/more-queries.jsonl ""; python3 -I scripts/cmp.py data/more-queries.jsonl back.jsonl new-more.jsonl --http
echo "== killed stores of 0.1.0 are checked on the Mac only"; rm -rf $W
