#!/bin/bash
# The load on 4 and on 8 CPUs of the machine: main and the new build in turn, no write log, the disk at rest after the
# merges. usage: cpus.sh <rounds> <set ...>
. "$(dirname "$0")/lib.sh"
export QUERY=0 O=$O/cpus; mkdir -p "$O"
N=$1; shift
for r in $(seq 1 "$N"); do for n in 4 8; do for set in "$@"; do
  export PIN="taskset -c 0-$((n - 1))"
  if [ $((r % 2)) = 1 ]; then one "cpu$n-r$r-$set-main2" main2 "$set" none; MERGE=1 one "cpu$n-r$r-$set-groups" groups "$set" none
  else MERGE=1 one "cpu$n-r$r-$set-groups" groups "$set" none; one "cpu$n-r$r-$set-main2" main2 "$set" none; fi
done; done; done
echo CPUS DONE
