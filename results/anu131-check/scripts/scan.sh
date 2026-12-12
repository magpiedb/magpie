#!/bin/bash
# The cheap wins, a first look: one load each, answers and disk checked. No change of Tantivy.
#   usage: scan.sh <list>   the lists: alloc | workers | commit | second | third | lean | more | merge | final
. /mnt/nvme/job/lib.sh
JE="LD_PRELOAD=/usr/lib64/libjemalloc.so.2"
HUGE="GLIBC_TUNABLES=glibc.malloc.hugetlb=1"
win() { # <set> <name> <workers> <group MiB> <readers, 0: the one caller of today> [NAME=value ...]
  local s=$1 n=$2 w=$3 g=$4 r=$5; shift 5
  [ $r = 0 ] || set -- TRY_READERS=$r "$@"
  one ${PRE:-third}-$s-$n ${BIN:-try3} $s ${DUR:-none} TRY_THREADS=$w TRY_GROUP_MB=$g TRY_HEAP_MB=$((g * w / 2)) TRY_COMMIT_MB=8192 TRY_QUEUE_MB=8192 TRY_ROOM_MB=256 TRY_WAITING=1 "$@"
}
case "$1" in
alloc)   # the allocator and the build, the code unchanged (binary of main)
  cat /sys/kernel/mm/transparent_hugepage/enabled > "$O/thp.txt"; getconf PAGESIZE >> "$O/thp.txt"
  for s in small heavy; do
    one scan-$s-jemalloc base $s none $JE
    one scan-$s-hugepages base $s none $HUGE
    one scan-$s-lto lto $s none
    one scan-$s-ltocpu ltocpu $s none
  done ;;
workers) # whole groups of 64 MiB of text, one group = one segment (the heap of a worker is under one group)
  for s in small heavy real-wildchat; do
    for n in 1 2 4 8; do
      one scan-$s-w$n try $s none TRY_THREADS=$n TRY_GROUP_MB=64 TRY_HEAP_MB=$((64 * n)) TRY_COMMIT_MB=$((96 * n)) TRY_QUEUE_MB=2048
    done
  done ;;
commit)  # one worker, as today; only fewer commits
  for s in small heavy; do
    one scan-$s-c256 try $s none TRY_COMMIT_MB=256 TRY_QUEUE_MB=1024
    one scan-$s-soon try $s none TRY_SOON=1
  done ;;
second)  # the second set of knobs (binary try2; only `small` ran, then try3 took its place): N workers and G MiB of
         # text per group, one commit at the end; R reader threads; at most K groups wait for a worker.
         # w4-g128-r4 stood still for ever (a fault of this try code): a group did not fill the heap of its worker, so
         # the worker waited for one more group, and the writer waited for a worker that starts a segment.
  x() { # <set> <name> <workers> <group MiB> <heap MiB per worker> <readers or 0> <waiting>
    local r=(); [ $6 = 0 ] || r=(TRY_READERS=$6)
    one second-$1-$2 try2 $1 none TRY_THREADS=$3 TRY_GROUP_MB=$4 TRY_HEAP_MB=$(($5 * $3)) TRY_COMMIT_MB=8192 TRY_QUEUE_MB=8192 TRY_WAITING=$7 "${r[@]}"
  }
  for s in small; do
    x $s w8-g64 8 64 64 0 1
    x $s w8-g64-r4 8 64 64 4 1
    x $s w8-g32-r4 8 32 32 4 2
    x $s w8-g128-r4 8 128 128 4 1
    x $s w8-raw64-r4 8 49 49 4 1
  done ;;
third)   # try3: the heap of a worker is half a group, so one group = one segment; 256 MiB of writes wait at most (the
         # default of a store), one group waits; one commit at the end
  for s in ${SETS:-real-wildchat small heavy}; do
    win $s w8-g64 8 64 0
    win $s w8-g64-r4 8 64 4
    win $s w8-g128 8 128 0
    win $s w8-g128-r4 8 128 4
    win $s w4-g128-r4 4 128 4
  done ;;
lean)    # the memory of it, on the data set that needs most
  PRE=lean; export MEM=1
  one lean-heavy-base base heavy none
  win heavy w8-g128 8 128 0
  win heavy w8-g128-jemalloc 8 128 0 $JE
  win heavy w8-g128-arenas 8 128 0 MALLOC_ARENA_MAX=2
  win heavy w8-g128-room64 8 128 0 TRY_ROOM_MB=64
  win heavy w4-g128 4 128 0
  win heavy w4-g64 4 64 0
  win heavy w4-g64-jemalloc 4 64 0 $JE ;;
more)    # a commit every 1 GiB of raw lines (8 groups) in place of one at the end; today's loader with one commit at the end
  PRE=more
  for s in small real-wildchat heavy; do win $s w8-g128-c1024 8 128 0 TRY_COMMIT_MB=1024; done
  for s in small real-wildchat heavy; do one more-$s-today-one-commit try3 $s none TRY_COMMIT_MB=8192 TRY_QUEUE_MB=8192 TRY_ROOM_MB=256; done ;;
merge)   # try4: what the merges cost, and the case that loses: `small` with a commit after 1 GiB makes 8 segments, and
         # the rule then joins all 8 on one thread while `close` waits. TRY_FINAL_MB=64: a segment of a whole group is
         # finished (Options::final_segment_bytes), so nothing is joined in the load; on a later open the rule may do it
  PRE=merge BIN=try4; export QUERY_RUNS=8
  for k in 1 2 3; do
    win small w8-g128-c1024-$k 8 128 0 TRY_COMMIT_MB=1024
    win small w8-g128-c1024-final-$k 8 128 0 TRY_COMMIT_MB=1024 TRY_FINAL_MB=64
    win heavy w8-g128-final-$k 8 128 0 TRY_FINAL_MB=64
  done
  win small w8-g64-final 8 64 0 TRY_FINAL_MB=32
  win heavy w8-g128-r4-final 8 128 4 TRY_FINAL_MB=64
  for s in small real-wildchat heavy; do one merge-$s-today-final try4 $s none TRY_FINAL_MB=16; done ;;   # 17 / 14 / 64 segments of one commit each
final)   # the winner against main, three rounds in turn, the queries timed too (8 runs each); then with the log on;
         # then as upserts (what `magpie-server import` sends), with and without the groups
  PRE=win; export QUERY_RUNS=8
  for s in small real-wildchat heavy; do
    for k in 1 2 3; do
      one final-$s-none-$k base $s none
      win $s w8-g128-$k 8 128 0
      win $s w8-g128-r4-$k 8 128 4
    done
  done
  for s in small real-wildchat heavy; do
    for k in 1 2 3; do
      DUR=disk win $s disk-w8-g128-$k 8 128 0
      DUR=disk win $s disk-w8-g128-r4-$k 8 128 4
      [ $s = small ] || one final-$s-disk-$k base $s disk
    done
  done
  one upsert-small-today try3 small none TRY_READERS=1 TRY_UPSERT=1
  PRE=upsert win small w8-g128-r4 8 128 4 TRY_UPSERT=1 ;;
esac
echo done > "$O/scan-$1.done"
