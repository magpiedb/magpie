# a3_libs.sh: the library doors. Each store of 0.1.0 is asked by the new code (a copy), then both versions write the same "more" into their own copy, then 0.1.0 opens the store of the new code.
# usage: a3_libs.sh node|python|rust
D=$1; cd /tmp/rel-bar; export BRIEF=1; L=~/magpie-work-notes/2026-12-12/release-bar/a3-$D.log; W=/tmp/rel-bar/work-lib-$D; rm -rf $W; mkdir $W; : > $L
R=${REPO:?the folder of this repo}
say() { echo "$(date +%T) $*" | tee -a $L; }
case $D in
  node)   old() { node scripts/drv.mjs /tmp/rel-bar/node010/node_modules/magpiedb "$@"; }; new() { node scripts/drv.mjs $R/bindings/node "$@"; }; ST=node010; REF=ans/node-q010.jsonl ;;
  python) old() { py010/.venv/bin/python -I scripts/drv.py "$@"; }; new() { $R/bindings/python/.venv/bin/python -I scripts/drv.py "$@"; }; ST=py010; REF=ans/py-q010.jsonl ;;
  rust)   old() { /tmp/rel-bar-t010/release/rsdrv010 "$@"; }; new() { /tmp/rel-bar-t/release/rsdrvnew "$@"; }; ST=rs010; REF=ans/rs-q010.jsonl
          if [ ! -d stores/rs010 ]; then old stores/rs010 '{"durability":"os"}' data/writes.jsonl ans/rs-w010.jsonl; say "0.1.0 (rust) writes, exit $?"; cp -R stores/rs010 $W/ref; old $W/ref '{"durability":"os"}' data/queries.jsonl $REF; say "0.1.0 (rust) answers, exit $?"; fi ;;
esac
OS='{"durability":"os"}'; PI='{"durability":"os","pieces":true}'; RO='{"readOnly":true}'
cmpr() { python3 -I scripts/cmp.py "$@" | tee -a $L; }
echo "new is: $(new 2>&1 | head -1 | cut -c1-100)" >> $L
for m in "$OS" "$PI" "$RO"; do rm -rf $W/a; cp -R stores/$ST $W/a; new $W/a "$m" data/queries.jsonl $W/a.jsonl; say "new asks the store of 0.1.0 ($m), exit $?"; cmpr data/queries.jsonl $REF $W/a.jsonl; done
# crosswise: the store that the SERVER of 0.1.0 wrote, and a tenant of it
for s in srv010 ten010/acme ex; do q=data/queries.jsonl; [ $s = ten010/acme ] && q=data/acme/queries.jsonl; [ $s = ex ] && q=data/ex/q.jsonl
  rm -rf $W/o $W/n; cp -R stores/$s $W/o; cp -R stores/$s $W/n; old $W/o "$OS" $q $W/o.jsonl; new $W/n "$OS" $q $W/n.jsonl; say "crosswise $s, exit $?"; cmpr $q $W/o.jsonl $W/n.jsonl; done
# more writes by both, each on its own copy; then a reopen
rm -rf $W/o $W/n; cp -R stores/$ST $W/o; cp -R stores/$ST $W/n
old $W/o "$OS" data/more-writes.jsonl $W/ow.jsonl; say "0.1.0 writes more, exit $?"; new $W/n "$OS" data/more-writes.jsonl $W/nw.jsonl; say "new writes more, exit $?"
old $W/o "$OS" data/more-queries.jsonl $W/o2.jsonl; new $W/n "$OS" data/more-queries.jsonl $W/n2.jsonl; say "both asked after a reopen"; cmpr data/more-queries.jsonl $W/o2.jsonl $W/n2.jsonl
# the way back: 0.1.0 opens the store that the new code wrote, then writes, and the new code opens it again
cp -R $W/n $W/b; old $W/b "$OS" data/more-queries.jsonl $W/b.jsonl; say "the way back: 0.1.0 asks the store of the new code, exit $?"; cmpr data/more-queries.jsonl $W/n2.jsonl $W/b.jsonl
# a store that only the new code ever wrote, with pieces, opened by 0.1.0 with and without pieces
new $W/f "$PI" data/writes.jsonl $W/fw.jsonl; say "new makes a store with pieces, exit $?"; cp -R $W/f $W/f2; new $W/f "$OS" data/queries.jsonl $W/f.jsonl; old $W/f2 "$OS" data/queries.jsonl $W/f2.jsonl; say "0.1.0 asks it, exit $?"; cmpr data/queries.jsonl $W/f.jsonl $W/f2.jsonl
say "errors in the write answers: $(grep -c '"err"' $W/ow.jsonl) by 0.1.0, $(grep -c '"err"' $W/nw.jsonl) by the new code"
rm -rf $W/[a-z] $W/f2; say done
