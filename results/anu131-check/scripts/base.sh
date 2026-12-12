#!/bin/bash
# The base: three rounds of the plain load (no profiler), main and the commit of F105 back to back, then with the write log.
. /mnt/nvme/job/lib.sh
one warm-dev base dev none
for r in 1 2 3; do
  for s in small real-wildchat heavy; do
    one base-$s-none-$r base $s none
    one f105-$s-none-$r f105 $s none
  done
done
for r in 1 2 3; do one base-small-disk-$r base small disk; done
for s in real-wildchat heavy; do one base-$s-disk-1 base $s disk; done
echo done > "$O/base.done"
