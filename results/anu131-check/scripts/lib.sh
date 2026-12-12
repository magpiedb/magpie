# ANU-131, on the machine of bench/ec2/fair.sh (m7gd.4xlarge). Sourced by the job scripts. One load = one line of
# /mnt/nvme/out/runs.jsonl: counts, times and sizes only, never a text of a data set.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo HOME=/root PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH
export MAGPIE_BENCH_PIECES=0
R=/mnt/nvme/magpie O=/mnt/nvme/out W=/mnt/nvme/work B=/mnt/nvme/bin V=zstd9-b1048576
mkdir -p "$O" "$W" "$B"

quiet() { # a load starts only under a 1-minute load of 2 (the rule of bench/fair-quiet.mjs)
  while awk '{exit !($1 >= 2)}' /proc/loadavg; do sleep 5; done
}

# one <label> <binary> <set> <none|disk> [NAME=value ...]: load (open to close), disk at rest, Q1 to Q8 once each (QUERY_RUNS: more, for their times)
one() {
  local label=$1 bin=$2 set=$3 dur=$4; shift 4
  local s=$W/$label rc
  [ ! -e "$s" ] || { echo "$s exists"; return 1; }
  cat "$R/data/$set/spans.ndjson" > /dev/null   # the input is in the page cache, as after the hashing of a fair run
  quiet
  if [ "${MEM:-0}" = 1 ]; then   # the largest anonymous and file-backed memory, read 5 times a second
    (until p=$(pgrep -n -f "^$B/$bin ingest"); do sleep 0.1; done
     while [ -r /proc/$p/status ]; do awk '/RssAnon|RssFile/ {printf "%s ", $2} END {print ""}' /proc/$p/status; sleep 0.2; done 2> /dev/null |
       awk 'NF == 2 {if ($1 > a) a = $1; if ($2 > f) f = $2; if ($1 + $2 > t) t = $1 + $2} END {print a * 1024, f * 1024, t * 1024}' > "$O/$label.mem") &
  fi
  /usr/bin/time -v -o "$O/$label.time" timeout -k 5 ${LIMIT:-400} env MAGPIE_DURABILITY="$dur" "$@" ${WRAP:-} "$B/$bin" ingest "$R/data/$set" "$s" $V > "$O/$label.log" 2>&1
  rc=$?
  node "$R/bench/fair-disk.mjs" rest "$s.ingest.json" >> "$O/$label.log" 2>&1 || rc=$((rc + 100))
  if [ "${QUERY:-1}" = 1 ]; then
    MAGPIE_BENCH_RUNS=${QUERY_RUNS:-1} "$B/$bin" query "$R/data/$set" "$s" $V "$set" "$s.q.json" >> "$O/$label.log" 2>&1 || rc=$((rc + 1000))
  fi
  node "$O/../job/line.mjs" "$label" "$bin" "$set" "$dur" "$s" "$O/$label.time" "$rc" "$*" >> "$O/runs.jsonl"
  tail -n 1 "$O/runs.jsonl" | cut -c1-420
  case "$set" in real-*) rm -f "$O/$label.log" ;; esac   # a log of a private data set stays on the machine's work disk only
  rm -rf "$s" "$s.ingest.json" "$s.q.json"
}
