#!/bin/bash
# An upgrade on a volume that is too small, and on one that another program fills while the upgrade copies: a real ext4
# volume of its own (a file as a disk), as root. The store must be as it was, byte for byte, and the next try must work.
# Prints counts and the lines of the command, no text of a data set (`small` is synthetic).
. "$(dirname "$0")/lib.sh"
M=/mnt/nvme/small-disk; mkdir -p $M
umount $M 2> /dev/null; rm -f $W/disk.img; truncate -s 1900M $W/disk.img; mkfs.ext4 -q -m 0 $W/disk.img; mount -o loop $W/disk.img $M
cp -a $W/old-small $M/store
# Every file but the lock: its hash.
sums() { (cd $M/store && find . -type f ! -name '*.lock' -print0 | sort -z | xargs -0 sha256sum | sha256sum | cut -c1-16); }
free() { df -B1M --output=avail $M | tail -1 | tr -d ' '; }
say() { "$B/${NEW:-new}" upgrade "$@" --dir $M/store 2>&1 > $W/disk.out | head -2 | cut -c1-620; echo "exit ${PIPESTATUS[0]}"; }
before=$(sums)
echo "== the volume has no room: the room check ($(free) MB free, the reserve is 600 MB)"
say --min-free-mb 600; [ "$(sums)" = "$before" ] && echo "every file of the store is as before" || echo "CHANGED"
echo "== another program fills the volume while the upgrade copies (the reserve is 50 MB)"
(for i in $(seq 600); do [ -e $M/store/gen-0000000002 ] && sleep 4 && fallocate -l $(($(free) - 20))M $M/filler && break; sleep 0.05; done) & f=$!
say --min-free-mb 50; wait $f; ls -la $M/filler | awk '{print "the other program took " int($5 / 1048576) " MB"}'
[ "$(sums)" = "$before" ] && echo "every file of the store is as before" || echo "CHANGED"
ls -d $M/store/gen-* 2> /dev/null || echo "no folder of the upgrade is left"
rm $M/filler
echo "== the other program is gone: the command again ($(free) MB free)"
 say --min-free-mb 50
python3 -c 'import json,sys; r = json.load(open(sys.argv[1])); print(r["spans"], "spans")' $W/disk.out
umount $M; rm -rf $M $W/disk.img $W/disk.out
echo DISK DONE
