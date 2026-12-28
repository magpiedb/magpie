#!/bin/bash
# Kills a process that publishes a pack before and after EACH of its system calls that make something durable or
# visible (over all threads: review/stop.c), then opens the store and compares every text.
#   review/crash.sh <binary of review_crash_child> <scratch folder>
# Each stop gets a new folder under a new mktemp folder.
set -u
bin=${1:?the binary}; w=$(mktemp -d -p "${2:?a scratch folder}" crash.XXXXXX) || exit 1
gcc -shared -fPIC -O1 -w -o "$w/stop.so" "$(dirname "$0")/stop.c" -ldl || exit 1
run() { REVIEW_CRASH="$1 $2" "$bin" child --exact --nocapture --test-threads=1; }
publish() { LD_PRELOAD="$w/stop.so" REVIEW_CRASH="publish $1" "$bin" child --exact --nocapture --test-threads=1; }
run make "$w/base" >/dev/null || { echo "FAIL: make"; exit 1; }
cp -r "$w/base" "$w/s0"
STOP_LOG="$w/calls" publish "$w/s0" >/dev/null || { echo "FAIL: publish"; exit 1; }
# The shim sees every call that strace sees after the mark?
cp -r "$w/base" "$w/s00"
strace -f -o "$w/trace" -E LD_PRELOAD="$w/stop.so" -E REVIEW_CRASH="publish $w/s00" -e trace=fsync,fdatasync,rename,renameat,renameat2,unlink,unlinkat,mkdir,mkdirat,link,linkat,ftruncate,msync "$bin" child --exact --nocapture --test-threads=1 >/dev/null
echo "calls of one publish, as the shim counts them:"; cut -d' ' -f2 "$w/calls" | sort | uniq -c
echo "the whole process, as strace counts them:"; grep -oE "^[0-9]+ +[a-z0-9]+\(" "$w/trace" | awk '{print $2}' | sort | uniq -c
total=$(wc -l < "$w/calls"); bad=0; stops=0; killed=0
for when in before after; do
  for n in $(seq 1 "$total"); do
    stops=$((stops + 1)); s="$w/$when$n"; cp -r "$w/base" "$s"
    STOP_AT=$n STOP_WHEN=$when publish "$s" >"$w/out" 2>&1; [ $? = 137 ] && killed=$((killed + 1))
    out=$(run look "$s" 2>&1) || { bad=$((bad + 1)); echo "BAD $when call $n ($(sed -n "${n}p" "$w/calls")): $(echo "$out" | grep -m2 -E 'panicked|damaged' -A1 | head -3)"; }
    echo "$out" | grep -o -m1 "look: .*" >> "$w/looks"
  done
done 2>/dev/null
echo "stops $stops, killed $killed, bad stores $bad. The stores after the stop:"
sort "$w/looks" | uniq -c
[ $bad = 0 ]
