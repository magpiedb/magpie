# a7_backup.sh <new binary> <tag>: backups of stores that 0.1.0 wrote, and what 0.1.0 does with a copy that is not complete.
NEW=$1 TAG=$2; cd /tmp/rel-bar; OLD=srv010/magpie-server-0.1.0-macos-arm64/magpie-server; W=work-bak-$TAG; L=~/magpie-work-notes/2026-12-12/release-bar/a7-backup-$TAG.log
rm -rf $W; mkdir $W; : > $L
say() { echo "$(date +%T) $*" | tee -a $L; }
stopit() { kill $1; while kill -0 $1 2>/dev/null; do sleep .1; done; }
F=(--mask data/mask.json --prices data/prices.json --durability os)
ask() { # <binary> <store> <questions> <answers of reference> <name> [tenant]
  P=$(bash scripts/srv.sh $1 $W/$5.log 24740 --dir $2 $F)
  python3 -I scripts/drv_http.py http://127.0.0.1:24740 - $3 $W/$5.jsonl; say "$5: asked, exit $?"; stopit $P
  SHOW=0 python3 -I scripts/cmp.py $3 $4 $W/$5.jsonl --http --more | cut -c1-110 | tee -a $L; }
# 1. nobody runs on the store of 0.1.0
cp -R stores/srv010 $W/s1; H1=$(cd $W/s1 && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)
$NEW backup --dir $W/s1 --to $W/b1 >> $L 2>&1; say "1. backup of a closed store of 0.1.0, exit $?"
[ "$H1" = "$(cd $W/s1 && find . -type f | sort | xargs shasum -a 256 | shasum -a 256)" ] && say "1. the store did not change"
ask $NEW $W/b1 data/queries.jsonl ans/srv-q010.jsonl 1-restored-new
$NEW backup --dir $W/s1 --to $W/b1old >> $L 2>&1; ask $OLD $W/b1old data/queries.jsonl ans/srv-q010.jsonl 1-restored-by-0.1.0
# 2. the server of 0.1.0 runs on the store
cp -R stores/srv010 $W/s2; P=$(bash scripts/srv.sh $OLD $W/s2.log 24741 --dir $W/s2 $F)
$NEW backup --dir $W/s2 --to $W/b2 >> $L 2>&1; say "2. backup while 0.1.0 runs, exit $?"; stopit $P
[ -d $W/b2 ] && ask $NEW $W/b2 data/queries.jsonl ans/srv-q010.jsonl 2-restored-new
# 3. the new server runs on the store, after more writes
cp -R stores/srv010 $W/s3; P=$(bash scripts/srv.sh $NEW $W/s3.log 24741 --dir $W/s3 $F --no-builtin-prices)
python3 -I scripts/drv_http.py http://127.0.0.1:24741 - data/more-otlp.jsonl $W/w.jsonl
$NEW backup --dir $W/s3 --to $W/b3 >> $L 2>&1; say "3. backup while the new server runs, exit $?"; stopit $P
ask $NEW $W/b3 data/more-queries.jsonl ans/srv-more-by-old.jsonl 3-restored-new
# 4. tenants
cp -R stores/ten010 $W/t; P=$(bash scripts/srv.sh $NEW $W/t.log 24741 --tenants-dir $W/t --auth trusted-header --pieces --durability os)
$NEW backup --tenants-dir $W/t --to $W/bt >> $L 2>&1; say "4. backup of every tenant, exit $?"; stopit $P; ls $W/bt >> $L
P=$(bash scripts/srv.sh $NEW $W/bt.log 24741 --tenants-dir $W/bt --auth trusted-header --pieces --durability os)
for t in acme beta gamma; do python3 -I scripts/drv_http.py http://127.0.0.1:24741 $t data/$t/queries.jsonl $W/bt-$t.jsonl; say "4. $t asked, exit $?"; SHOW=0 python3 -I scripts/cmp.py data/$t/queries.jsonl ans/ten-$t-q010.jsonl $W/bt-$t.jsonl --http | cut -c1-110 | tee -a $L; done; stopit $P
# 5. a killed store of 0.1.0: writes that are only in the log
cp -R stores/kill-long/kill-0 $W/k; $NEW backup --dir $W/k --to $W/bk >> $L 2>&1; say "5. backup of a killed store of 0.1.0, exit $? (it must refuse: accepted writes are only in the log)"; ls -d $W/bk 2>&1 | tee -a $L
# 6. a backup that is killed: what 0.1.0 does with the folder
for d in .002 .005 .01 .02 .03 .05; do
  rm -rf $W/bx; $NEW backup --dir $W/s3 --to $W/bx > $W/bx.log 2>&1 & p=$!; sleep $d; kill -9 $p 2>/dev/null; wait $p 2>/dev/null
  st="no folder"; [ -d $W/bx ] && st="$(ls -A $W/bx | wc -l | tr -d ' ') files, mark: $([ -e $W/bx/backup-unfinished ] && echo yes || echo no), record: $([ -e $W/bx/store.json ] && echo yes || echo no)"
  for B in $NEW $OLD; do
    [ -d $W/bx ] || continue; rm -rf $W/by; cp -R $W/bx $W/by
    $B --dir $W/by --http-addr 127.0.0.1:24742 --grpc-addr 127.0.0.1:24743 > $W/by.log 2>&1 & q=$!; sleep 1.5
    if kill -0 $q 2>/dev/null; then r="STARTED: $(curl -s http://127.0.0.1:24742/v1/count -d '{"filter":{}}')"; kill $q; else r="refused"; fi; wait $q 2>/dev/null
    say "6. killed after $d s ($st): $($B --version | cut -c1-44): $r: $(head -1 $W/by.log | cut -c1-230)"
  done; [ -d $W/bx ] || say "6. killed after $d s: $st"
done
say done
