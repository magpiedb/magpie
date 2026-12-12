# a3_server.sh <new server binary> <tag>: the stores of 0.1.0 in the new server: the same questions, more writes, a reopen, the questions again.
NEW=$1 TAG=$2; cd /tmp/rel-bar; S=scripts; A=ans; W=work-$TAG; L=~/magpie-work-notes/2026-12-12/release-bar/a3-server-$TAG.log
rm -rf $W; mkdir -p $W
say() { echo "$(date +%T) $*" | tee -a $L; }
: > $L
stopit() { kill $1; while kill -0 $1 2>/dev/null; do sleep .1; done; }
# 1. the store that the server of 0.1.0 wrote, with the same flags, and with --pieces
for f in plain pieces; do
  rm -rf $W/srv; cp -R stores/srv010 $W/srv
  X=(); [ $f = pieces ] && X=(--pieces)
  P=$(bash $S/srv.sh $NEW $W/srv-$f.log 24700 --dir $W/srv --mask data/mask.json --prices data/prices.json --durability os $X)
  python3 -I $S/drv_http.py http://127.0.0.1:24700 - data/queries.jsonl $A/srv-new-$f.jsonl; say "ask srv010 $f exit $?"
  python3 -I $S/cmp.py data/queries.jsonl $A/srv-q010.jsonl $A/srv-new-$f.jsonl --http >> $L 2>&1; say "compare srv010 $f exit $?"
  stopit $P
  # write more, stop, open again: the old questions about old rows and the new questions
  P=$(bash $S/srv.sh $NEW $W/srv-$f-2.log 24700 --dir $W/srv --mask data/mask.json --prices data/prices.json --durability os $X)
  python3 -I $S/drv_http.py http://127.0.0.1:24700 - data/more-otlp.jsonl $A/srv-more-$f.jsonl; say "write more into srv010 $f exit $?"
  python3 -I $S/drv_http.py http://127.0.0.1:24700 - data/more-queries.jsonl $A/srv-more-q1-$f.jsonl; say "ask more, live, $f exit $?"
  stopit $P
  P=$(bash $S/srv.sh $NEW $W/srv-$f-3.log 24700 --dir $W/srv --mask data/mask.json --prices data/prices.json --durability os $X)
  python3 -I $S/drv_http.py http://127.0.0.1:24700 - data/more-queries.jsonl $A/srv-more-q2-$f.jsonl; say "ask more, after a reopen, $f exit $?"
  python3 -I $S/cmp.py data/more-queries.jsonl $A/srv-more-q1-$f.jsonl $A/srv-more-q2-$f.jsonl >> $L 2>&1; say "compare live against reopened $f exit $?"
  stopit $P
done
# 2. tenants
rm -rf $W/ten; cp -R stores/ten010 $W/ten
P=$(bash $S/srv.sh $NEW $W/ten.log 24700 --tenants-dir $W/ten --auth trusted-header --pieces --durability os)
for t in acme beta gamma; do
  python3 -I $S/drv_http.py http://127.0.0.1:24700 $t data/$t/queries.jsonl $A/ten-$t-new.jsonl; say "ask tenant $t exit $?"
  python3 -I $S/cmp.py data/$t/queries.jsonl $A/ten-$t-q010.jsonl $A/ten-$t-new.jsonl --http >> $L 2>&1; say "compare tenant $t exit $?"
done
stopit $P
say done
