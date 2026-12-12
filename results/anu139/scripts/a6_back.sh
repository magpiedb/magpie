# a6_back.sh <new binary> <tag>: 0.1.0 opens stores that the new code wrote.
NEW=$1 TAG=$2; cd /tmp/rel-bar; OLD=srv010/magpie-server-0.1.0-macos-arm64/magpie-server; W=work-back-$TAG; L=~/magpie-work-notes/2026-12-12/release-bar/a6-back-$TAG.log
rm -rf $W; mkdir $W; : > $L
say() { echo "$(date +%T) $*" | tee -a $L; }
stopit() { kill $1; while kill -0 $1 2>/dev/null; do sleep .1; done; }
F=(--mask data/mask.json --prices data/prices.json --durability os)
for mode in plain pieces; do
  X=(); [ $mode = pieces ] && X=(--pieces)
  # 1. a store of 0.1.0, then written by the new code, then back to 0.1.0
  cp -R stores/srv010 $W/s-$mode
  P=$(bash scripts/srv.sh $NEW $W/s-$mode-new.log 24730 --dir $W/s-$mode $F --no-builtin-prices $X)
  python3 -I scripts/drv_http.py http://127.0.0.1:24730 - data/more-otlp.jsonl $W/w.jsonl; say "$mode: the new code writes more, exit $?"
  python3 -I scripts/drv_http.py http://127.0.0.1:24730 - data/more-queries.jsonl $W/$mode-new.jsonl; stopit $P
  P=$(bash scripts/srv.sh $OLD $W/s-$mode-old.log 24730 --dir $W/s-$mode $F $X)
  python3 -I scripts/drv_http.py http://127.0.0.1:24730 - data/more-queries.jsonl $W/$mode-old.jsonl; say "$mode: 0.1.0 opens it and answers, exit $?"
  SHOW=2 python3 -I scripts/cmp.py data/more-queries.jsonl $W/$mode-old.jsonl $W/$mode-new.jsonl --http --more | cut -c1-500 >> $L; say "$mode: compared"
  # 2. 0.1.0 writes into it, and the new code opens it again
  python3 - $mode <<'P2'
import http.client,json,sys
c=http.client.HTTPConnection('127.0.0.1',24730)
c.request('POST','/v1/traces',json.dumps({"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":"0"*30+"77","spanId":"00000000000000aa","name":"back","startTimeUnixNano":"1764000000000000000","endTimeUnixNano":"1764000001000000000","attributes":[{"key":"gen_ai.prompt","value":{"stringValue":"writtenbackwards"}}]}]}]}]}),{'content-type':'application/json'}); r=c.getresponse(); r.read(); assert r.status==200
P2
  sleep 2; python3 -I scripts/drv_http.py http://127.0.0.1:24730 - data/more-queries.jsonl $W/$mode-old2.jsonl; stopit $P
  P=$(bash scripts/srv.sh $NEW $W/s-$mode-new2.log 24730 --dir $W/s-$mode $F --no-builtin-prices $X)
  python3 -I scripts/drv_http.py http://127.0.0.1:24730 - data/more-queries.jsonl $W/$mode-new2.jsonl; say "$mode: the new code opens it again, exit $?"
  curl -s http://127.0.0.1:24730/v1/count -d '{"filter":{"text":{"words":"writtenbackwards"}}}' >> $L; echo >> $L; stopit $P
  SHOW=2 python3 -I scripts/cmp.py data/more-queries.jsonl $W/$mode-old2.jsonl $W/$mode-new2.jsonl --http --more | cut -c1-500 >> $L; say "$mode: compared again"
done
