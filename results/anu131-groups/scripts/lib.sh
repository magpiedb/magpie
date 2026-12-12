# ANU-131, the groups: on the machine of bench/ec2/fair.sh (m7gd.4xlarge). Sourced by the job scripts. One load = one
# line of /mnt/nvme/out/runs.jsonl: counts, times and sizes only, never a text of a data set.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo HOME=/root PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH
export MAGPIE_BENCH_PIECES=0 TMPDIR=/mnt/nvme/tmp
R=${R:-/mnt/nvme/magpie} D=/mnt/nvme/magpie/data O=${O:-/mnt/nvme/out} W=/mnt/nvme/work B=/mnt/nvme/bin V=zstd9-b1048576
J=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
mkdir -p "$O" "$W" "$B"

quiet() { # a timed step starts when the CPUs were at most 2% busy for 5 seconds in a row and no write waits for the disk.
  # (bench/fair-quiet.mjs waits for a 1-minute load under 2. That number takes 100 s to fall after a load with 12 threads,
  # and says nothing about now.)
  local calm=0 busy all b a
  sync
  read -r busy all < <(awk '/^cpu / {t = 0; for (i = 2; i <= 9; i++) t += $i; print t - $5 - $6, t}' /proc/stat)
  while [ $calm -lt 5 ]; do
    sleep 1
    read -r b a < <(awk '/^cpu / {t = 0; for (i = 2; i <= 9; i++) t += $i; print t - $5 - $6, t}' /proc/stat)
    if [ $(((b - busy) * 100)) -le $(((a - all) * 2)) ]; then calm=$((calm + 1)); else calm=0; fi
    busy=$b all=$a
  done
}

memory_of() { # <pattern> <file>: the most anonymous and file-backed memory of the process, read 5 times a second
  (until p=$(pgrep -n -f "$1"); do sleep 0.05; done
   while [ -r /proc/$p/status ]; do awk '/RssAnon|RssFile/ {printf "%s ", $2} END {print ""}' /proc/$p/status; sleep 0.2; done 2> /dev/null |
     awk 'NF == 2 {if ($1 > a) a = $1; if ($2 > f) f = $2; if ($1 + $2 > t) t = $1 + $2} END {print a * 1024, f * 1024, t * 1024}' > "$2") &
  SAMPLER=$!
}

# one <label> <binary> <set> <none|disk> [NAME=value ...]: load (open to close), disk at rest and Q1 to Q8 (QUERY_RUNS
# each, default 1); PIN="taskset -c 0-3" loads on 4 CPUs (the store counts those it may use); with MERGE=1 then the merges that wait, and disk and queries again. KEEP=1 keeps the store.
one() {
  local label=$1 bin=$2 set=$3 dur=$4; shift 4
  local s=$W/$label rc=0
  [ ! -e "$s" ] || { echo "$s exists"; return 1; }
  cat "$D/$set/spans.ndjson" > /dev/null   # the input is in the page cache, as after the hashing of a fair run
  quiet
  memory_of "^$B/$bin ingest" "$O/$label.mem"
  /usr/bin/time -v -o "$O/$label.time" ${PIN:-} timeout -k 5 ${LIMIT:-400} env MAGPIE_DURABILITY="$dur" "$@" "$B/$bin" ingest "$D/$set" "$s" $V > "$O/$label.log" 2>&1 || rc=$?
  wait $SAMPLER
  ask() { # <suffix>
    node "$R/bench/fair-disk.mjs" rest "$s.ingest.json" >> "$O/$label.log" 2>&1 || rc=$((rc + 100))
    cp "$s.ingest.json" "$s.ingest.$1.json"
    [ "${QUERY:-1}" = 1 ] || return 0
    quiet
    MAGPIE_BENCH_RUNS=${QUERY_RUNS:-1} "$B/$bin" query "$D/$set" "$s" $V "$set" "$s.q.$1.json" >> "$O/$label.log" 2>&1 || rc=$((rc + 1000))
  }
  ask load
  if [ "${MERGE:-0}" = 1 ]; then
    ${PIN:-} "$B/$bin" merge "$s" $V > "$s.merge.json" 2>> "$O/$label.log" || rc=$((rc + 10000))
    ask merged
  fi
  node "$J/line.mjs" "$label" "$bin" "$set" "$dur" "$s" "$O/$label" "$rc" "$*" >> "$O/runs.jsonl"
  tail -n 1 "$O/runs.jsonl" | cut -c1-900
  case "$set" in real-*) rm -f "$O/$label.log" ;; esac   # a log of a private data set leaves the machine never
  [ "${KEEP:-0}" = 1 ] || rm -rf "$s" "$s".*.json
}
