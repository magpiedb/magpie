#!/bin/bash
# Is every span of the winner's store the same as in the store of main? The export of both stores as a digest (lines, and
# the sum of the sha256 of each line: the same for the same spans in any order; `magpie-bench g6-digest`). Not timed.
. /mnt/nvme/job/lib.sh
D=/mnt/nvme/digest; mkdir -p $D
W="TRY_THREADS=8 TRY_GROUP_MB=128 TRY_HEAP_MB=512 TRY_COMMIT_MB=8192 TRY_QUEUE_MB=8192 TRY_ROOM_MB=256 TRY_WAITING=1 TRY_READERS=4"
echo '{"results":[{"key":"export","answer":{"lines":0,"multiset":null}}]}' > $D/none.json
digest() { # <set> <name> <oracle>: the answer, as the oracle of the next
  $B/try3 g6-digest $D/$1-$2 $V $D/$1-$2.json --oracle $3 > /dev/null 2>&1; local rc=$?
  jq -c --arg s $1 --arg n $2 --arg rc $rc '{set: $s, store: $n, same_as_main: (if $n == "main" then null else $rc == "0" end), lines: .results[0].answer.lines, bytes: .results[0].answer.bytes, multiset: .results[0].answer.multiset}' $D/$1-$2.json
  jq '{results: [{key: "export", answer: .results[0].answer}]}' $D/$1-$2.json > $D/$1-$2.oracle.json
}
for s in small real-wildchat heavy; do
  env MAGPIE_DURABILITY=none $B/base ingest $R/data/$s $D/$s-main $V > /dev/null 2>&1; digest $s main $D/none.json
  env MAGPIE_DURABILITY=none $W $B/try3 ingest $R/data/$s $D/$s-groups $V > /dev/null 2>&1; digest $s groups $D/$s-main.oracle.json
  env MAGPIE_DURABILITY=disk $W TRY_UPSERT=1 $B/try3 ingest $R/data/$s $D/$s-groups-upsert $V > /dev/null 2>&1; digest $s groups-upsert $D/$s-main.oracle.json
  rm -rf $D/$s-main $D/$s-groups $D/$s-groups-upsert
done | tee "$O/digest.jsonl"
