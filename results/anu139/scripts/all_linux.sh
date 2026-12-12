# all_linux.sh [steps]: every check of part A on ONE Linux arm64 machine, from nothing: the published 0.1.0 (server, npm, PyPI, crate) makes the stores,
# the code of this worktree opens them. Run it in the worktree, with bash: bash results/anu139/scripts/all_linux.sh. It needs node, uv, cargo, minio.
set -u; R=$PWD; W=/tmp/rel-bar; N=~/magpie-work-notes/2026-12-12/release-bar; export REPO=$R BRIEF=1; T=${CARGO_TARGET_DIR:-$R/target}; T=$(realpath -m $T)
rm -rf $W $N; mkdir -p $W/{data/ex,stores,ans,own,srv010,node010,py010,rs010/src,rsnew/src} $N; cp -R results/anu139/scripts $W/scripts; cd $W
# the scripts ran in zsh on a Mac: an array without quotes is all its items there, and the files have other names
sed -i -E 's/macos-arm64/linux-arm64/g; s/cp -c -R/cp -R/g; s/\$F\b/"${F[@]}"/g; s/\$X\b/"${X[@]}"/g; s#~/magpie-work-notes/2026-12-04/minio-bin/minio/[^ ]*/minio#minio#; s#^aws --endpoint-url.*; say "bucket#curl -s --aws-sigv4 aws:amz:us-east-1:s3 -u local-test:local-test-only -X PUT http://127.0.0.1:29000/rel; say "bucket#' scripts/a*.sh
sed -i -E 's/\$S( |\))/"${S[@]}"\1/g' scripts/a8_s3.sh; sed -i 's#/tmp/rel-bar-t010/release#/tmp/rel-bar/t010/release#; s#/tmp/rel-bar-t/release#/tmp/rel-bar/tnew/release#' scripts/a3_libs.sh
step() { local n=$1 s=$(date +%s); shift; "$@" > $N/$n.out 2>&1; local rc=$?; echo "$(date +%T) $n exit $rc ($(( $(date +%s) - s )) s)"; [ $rc = 0 ] || tail -5 $N/$n.out | cut -c1-300; }
echo "new code: $(git -C $R log -1 --format=%h) $(git -C $R status --short | wc -l) changed files"
V=https://github.com/magpiedb/magpie/releases/download/v0.1.0; n=magpie-server-0.1.0-linux-arm64
(cd srv010 && curl -sfLO $V/$n.tar.gz && curl -sfLO $V/SHA256SUMS && grep " $n.tar.gz" SHA256SUMS | sha256sum -c && tar -xzf $n.tar.gz)
(cd node010 && npm init -y > /dev/null && npm i --silent magpiedb@0.1.0 && echo "npm $(node -p 'require("magpiedb/package.json").version')")
(cd py010 && uv -q venv .venv && uv -q pip install --python .venv/bin/python magpiedb==0.1.0 && .venv/bin/python -c 'import importlib.metadata as m; print("PyPI", m.version("magpiedb"))')
for d in rs010 rsnew; do cp scripts/rsdrv/src/main.rs $d/src/; v='"=0.1.0"'; [ $d = rsnew ] && v="{ path = \"$R/crates/core\" }"; printf '[package]\nname = "rsdrv%s"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n[dependencies]\nmagpiedb = %s\nserde = "1"\nserde_json = "1"\n' ${d#rs} "$v" > $d/Cargo.toml; done; cp $R/Cargo.lock rsnew/
CARGO_TARGET_DIR=$W/t010 step build-rs010 cargo build --release --manifest-path rs010/Cargo.toml &
CARGO_TARGET_DIR=$W/tnew step build-rsnew cargo build --release --manifest-path rsnew/Cargo.toml &
(cd $R && step build-server cargo build --release --locked -p magpie-server; cp $(find $T/release -maxdepth 1 -name magpie-server) $W/own/; cd bindings/node && step build-node bash -c 'npm ci && npm run build'; cd ../python && step build-python bash -c 'uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" && .venv/bin/maturin develop --release --uv')
wait; OLD=$W/srv010/$n/magpie-server NEW=$W/own/magpie-server; $OLD --version; $NEW --version
# the made-up data
python3 -I scripts/gen.py data; for t in acme beta gamma; do RUNS=300 python3 -I scripts/gen.py data/$t > /dev/null; done; python3 -I scripts/tenants.py data
echo '{"rules":[{"builtin":"email"},{"builtin":"secret"},{"builtin":"credit_card","replace":"<card>"},{"name":"order","pattern":"ORD-[0-9]{8}"}],"dropAttributes":["tool.mode"]}' > data/mask.json
echo '{"perMillionTokens":{"gpt-4o":{"input":2.5,"output":10},"claude-sonnet-4":{"input":3,"output":15},"made-up-small":{"input":0.1,"output":0.4}}}' > data/prices.json
git -C $R show 057a1bcca6:testdata/query-examples.json > data/ex/v010.json; python3 -I scripts/examples.py data/ex/v010.json data/ex
# the stores of 0.1.0, and its answers
F=(--mask data/mask.json --prices data/prices.json --durability os); TF=(--auth trusted-header --pieces --durability os)
http() { python3 -I scripts/drv_http.py http://127.0.0.1:24711 "$@"; echo "0.1.0: $2 exit $?"; }
off() { kill $P; while kill -0 $P 2>/dev/null; do sleep .1; done; }
P=$(bash scripts/srv.sh $OLD $N/srv010.log 24711 --dir stores/srv010 "${F[@]}"); http - data/otlp.jsonl ans/srv-w.jsonl; http - data/queries.jsonl ans/srv-q010.jsonl; off
P=$(bash scripts/srv.sh $OLD $N/ten010.log 24711 --tenants-dir stores/ten010 "${TF[@]}"); for t in acme beta gamma; do http $t data/$t/otlp.jsonl ans/ten-$t-w.jsonl; http $t data/$t/queries.jsonl ans/ten-$t-q010.jsonl; done; off
cp -R stores/srv010 work-more; P=$(bash scripts/srv.sh $OLD $N/more010.log 24711 --dir work-more "${F[@]}"); http - data/more-otlp.jsonl ans/srv-more-w.jsonl; http - data/more-queries.jsonl ans/srv-more-by-old.jsonl; off
OS='{"durability":"os"}'; PK=$W/node010/node_modules/magpiedb; PY="$W/py010/.venv/bin/python -I"
node scripts/drv.mjs $PK stores/node010 $OS data/writes.jsonl ans/node-w.jsonl; cp -R stores/node010 work-n; node scripts/drv.mjs $PK work-n $OS data/queries.jsonl ans/node-q010.jsonl; echo "0.1.0: npm exit $?"
$PY scripts/drv.py stores/py010 '{"durability":"os","pieces":true}' data/writes.jsonl ans/py-w.jsonl; cp -R stores/py010 work-p; $PY scripts/drv.py work-p $OS data/queries.jsonl ans/py-q010.jsonl; echo "0.1.0: PyPI exit $?"
node scripts/drv.mjs $PK stores/ex $OS data/ex/w.jsonl ans/ex-w.jsonl; echo "0.1.0: examples exit $?"
echo "== the server"; step a3-server bash scripts/a3_server.sh $NEW linux; grep -hE '^\{|exit' $N/a3-server-linux.log
cp -R stores/srv010 work-m2; P=$(bash scripts/srv.sh $NEW $N/more-new.log 24711 --dir work-m2 "${F[@]}" --no-builtin-prices); python3 -I scripts/drv_http.py http://127.0.0.1:24711 - data/more-otlp.jsonl ans/m2w.jsonl; python3 -I scripts/drv_http.py http://127.0.0.1:24711 - data/more-queries.jsonl ans/m2.jsonl; off
echo "more writes by the new server, against 0.1.0 with the same writes:"; SHOW=0 python3 -I scripts/cmp.py data/more-queries.jsonl ans/srv-more-by-old.jsonl ans/m2.jsonl --http --more | cut -c1-200
echo "== the library doors"; for d in node python rust; do step a3-$d bash scripts/a3_libs.sh $d; echo "-- $d"; grep -hE '^\{|exit|errors' $N/a3-$d.log; done
echo "== the way back"; step a6 bash scripts/a6_back.sh $NEW linux; grep -hE '^\{|exit|^[0-9:]+ ' $N/a6-back-linux.log | cut -c1-200
echo "== a hard stop: 0.1.0 killed"; K="python3 -I scripts/kill_load.py $OLD stores"
$K/kill-one 14 > $N/k1.out 2>&1; $K/kill-pieces 4 --pieces --long > $N/k2.out 2>&1; $K/kill-long 8 --long > $N/k3.out 2>&1; $K/kill-tenants 5 --tenants --long > $N/k4.out 2>&1; tail -qn1 $N/k?.out
c() { python3 -I scripts/kill_check.py $1 stores/$2 --work $W/work-kill "${@:3}" > $N/c.out 2>&1; echo "$2 ${*:3} exit $?: $(tail -1 $N/c.out)"; grep FAULT $N/c.out | head -5; }
for m in "" --pieces; do c $NEW kill-one $m; c $NEW kill-pieces $m; c $NEW kill-long $m; c $NEW kill-tenants --tenants $m; done
echo "== a hard stop: the new server killed, opened by 0.1.0"; K="python3 -I scripts/kill_load.py $NEW stores"
$K/own-one 6 --long > $N/o1.out 2>&1; $K/own-pieces 4 --pieces --long > $N/o2.out 2>&1; $K/own-tenants 2 --tenants --long > $N/o3.out 2>&1
c $OLD own-one; c $OLD own-pieces --pieces; c $OLD own-tenants --tenants; echo "and by the new server:"; c $NEW own-one; c $NEW own-pieces --pieces; c $NEW own-tenants --tenants
echo "== backups"; step a7 bash scripts/a7_backup.sh $NEW linux; grep -hE '^\{|^[0-9:]+ ' $N/a7-backup-linux.log | cut -c1-260
echo "== S3 on MinIO"; step a8 bash scripts/a8_s3.sh $NEW linux; grep -hE '^\{|^[0-9:]+ ' $N/a8-s3-linux.log | cut -c1-200
echo "== a bigger store"; step a9 bash scripts/a9_big.sh ${BIG:-60}; cat $N/a9-big.log | cut -c1-200
cp -R stores/big work-big-n; node scripts/big.mjs hash $R/bindings/node work-big-n $OS; node scripts/drv.mjs $R/bindings/node work-big-n $OS data/big-q.jsonl ans/big-new.jsonl; echo "the new Node package, exit $?"; python3 -I scripts/cmp.py data/big-q.jsonl ans/big-010.jsonl ans/big-new.jsonl | cut -c1-200
rm -rf work-big-n; cp -R stores/big work-big-n; P=$(bash scripts/srv.sh $NEW $N/big-srv.log 24711 --dir work-big-n --durability os); python3 -I scripts/drv_http.py http://127.0.0.1:24711 - data/big-q.jsonl ans/big-srv.jsonl; off; P=$(bash scripts/srv.sh $OLD $N/big-srv0.log 24711 --dir stores/big --durability os); python3 -I scripts/drv_http.py http://127.0.0.1:24711 - data/big-q.jsonl ans/big-srv0.jsonl; off; echo "the server, new against 0.1.0:"; python3 -I scripts/cmp.py data/big-q.jsonl ans/big-srv0.jsonl ans/big-srv.jsonl --http | cut -c1-200
echo "== the limits of the READMEs"; node scripts/claims.mjs $R/bindings/node 2>&1 | tail -16
echo "== a new user"; mkdir -p $W/www/v0.2.0 $W/home; u=magpie-server-0.2.0-linux-arm64; mkdir $u; cp $NEW $u/; tar -czf www/v0.2.0/$u.tar.gz $u; (cd www/v0.2.0 && sha256sum $u.tar.gz > SHA256SUMS)
E="env -i HOME=$W/home PATH=/usr/bin:/bin"; $E MAGPIE_VERSION=0.2.0 MAGPIE_DOWNLOAD_URL=file://$W/www sh $R/scripts/install.sh | tail -2; echo "install exit $?"
$E $W/home/.local/bin/magpie-server demo --http-addr 127.0.0.1:24718 --grpc-addr 127.0.0.1:24717 > $N/demo.log 2>&1 & D=$!; for i in $(seq 60); do curl -s -o /dev/null http://127.0.0.1:24718/healthz && break; sleep .5; done; $W/home/.local/bin/magpie-server doctor --url http://127.0.0.1:24718; echo "doctor exit $?"; curl -s -o /dev/null -w 'viewer %{http_code}\n' http://127.0.0.1:24718/; kill $D
cd $R; echo "== the repo test"; cargo test --release -p magpiedb --test release_0_1_0 --test fixtures --test fixtures_more 2>&1 | grep -E '^test |^error'
rm -rf $W; echo end
