# a9_big.sh <rounds>: a bigger store of 0.1.0 (npm), opened by the new server and, when it is built, the new Node package.
cd /tmp/rel-bar; export BRIEF=1; L=~/magpie-work-notes/2026-12-12/release-bar/a9-big.log; : > $L; OLD=/tmp/rel-bar/node010/node_modules/magpiedb
say() { echo "$(date +%T) $*" | tee -a $L; }
rm -rf stores/big
node scripts/big.mjs make $OLD stores/big data/writes.jsonl $1 >> $L 2>&1; say "0.1.0 writes, exit $?, $(du -sm stores/big | cut -f1) MB"
cp -c -R stores/big work-big-o
grep -v '"call": "export' data/queries.jsonl > data/big-q.jsonl
node scripts/big.mjs hash $OLD work-big-o '{"durability":"os"}' >> $L 2>&1; say "0.1.0 hash, exit $?"
node scripts/drv.mjs $OLD work-big-o '{"durability":"os"}' data/big-q.jsonl ans/big-010.jsonl; say "0.1.0 answers $(wc -l < data/big-q.jsonl) questions, exit $?"
rm -rf work-big-o; say done
