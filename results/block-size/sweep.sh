cd /home/user/magpie; B=target/release/magpie-bench
for p in small heavy; do for b in 1048576 16384 65536 131072 262144; do v=zstd9-b$b
 S=/tmp/sweep/store; rm -rf $S
 $B ingest data/$p $S $v > /tmp/sweep/$p-$b-ingest.json 2>/tmp/sweep/$p-$b.err
 $B merge $S $v > /tmp/sweep/$p-$b-merge.json 2>>/tmp/sweep/$p-$b.err
 for i in 1 2 3; do $B traces $S $v 1000; done > /tmp/sweep/$p-$b-traces.json 2>>/tmp/sweep/$p-$b.err
 $B query data/$p $S $v $p /tmp/sweep/$p-$b-q.json > /tmp/sweep/$p-$b-q.log 2>&1
 $B extra data/$p $S $v > /tmp/sweep/$p-$b-x.log 2>&1; $B query-extra data/$p $S $v $p /tmp/sweep/$p-$b-q.json >> /tmp/sweep/$p-$b-x.log 2>&1
 echo "$(date +%T) $p $b exit $?" >> /tmp/sweep/done.txt
done; done; rm -rf $S; echo ALLDONE >> /tmp/sweep/done.txt
