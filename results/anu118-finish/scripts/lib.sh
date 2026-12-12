# Gate M of ANU-118, on the machine of bench/ec2/fair.sh (m7gd.4xlarge). Sourced by the job scripts. One upgrade = one
# line of /mnt/nvme/out/upgrades.jsonl: counts, times and sizes only, never a text of a data set.
export RUSTUP_HOME=/mnt/nvme/rustup CARGO_HOME=/mnt/nvme/cargo HOME=/root PATH=/mnt/nvme/cargo/bin:/usr/local/bin:$PATH
export MAGPIE_BENCH_PIECES=0 TMPDIR=/mnt/nvme/tmp
R=/mnt/nvme/magpie D=/mnt/nvme/magpie/data O=${O:-/mnt/nvme/out} W=/mnt/nvme/work B=/mnt/nvme/bin V=zstd9-b1048576
J=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
mkdir -p "$O" "$W"

quiet() { # a timed step starts when the CPUs were at most 2% busy for 5 seconds in a row and no write waits for the disk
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

cold() { quiet; echo 3 > /proc/sys/vm/drop_caches; } # the store is not in the memory of the system: as after a start of the machine

# old_store <set> [tail]: the store of format 14, $W/old-<set>. tail: the load is killed near its end with its write log on
# (Durability::Os), so the log holds what no commit has.
old_store() {
  local set=$1 s=$W/old-$1${2:+-$2} n
  [ ! -e "$s" ] || return 0
  if [ -z "${2:-}" ]; then
    "$B/bench14" ingest "$D/$set" "$s" $V > "$O/make-$set.log" 2>&1 || return 1
    "$B/bench14" merge "$s" $V >> "$O/make-$set.log" 2>&1   # the merges that a close does not wait for
  else
    # Killed when the log holds most of a load's commit: the sizes are in the line of the upgrade (tail_bytes).
    MAGPIE_DURABILITY=os "$B/bench14" ingest "$D/$set" "$s" $V > "$O/make-$set-tail.log" 2>&1 & local pid=$!
    while kill -0 $pid 2> /dev/null; do
      n=$(du -sb "$s/wal" 2> /dev/null | cut -f1)
      [ "${n:-0}" -ge $((${TAIL_MB:-200} << 20)) ] && [ "$(du -sb --exclude=wal "$s" | cut -f1)" -ge $((${BASE_MB:-200} << 20)) ] && break
      sleep 0.02
    done
    kill -9 $pid; wait $pid 2> /dev/null
  fi
  case "$set" in real-*) rm -f "$O/make-$set.log" "$O/make-$set-tail.log" ;; esac
  sync
}

# one <label> <program> <set> [NAME=value ...]: the command `magpie-server upgrade` on a copy of the old store, cold; then the
# 8 checked queries on the new store (not for a store with a tail: its spans are a part of the set).
one() {
  local label=$1 bin=$2 set=$3; shift 3
  local s=$W/run rc=0 ok=null
  rm -rf "$s" "$s".*; cp -a --reflink=always "$W/old-$set" "$s"
  "$B/$bin" upgrade --check --dir "$s" > "$O/$label.check.json" 2> "$O/$label.check.log"
  cold
  env "$@" python3 "$J/sample.py" "$s" "$O/$label.sample.json" "$O/$label.out.json" "$O/$label.log" -- "$B/$bin" upgrade --dir "$s" || rc=$?
  case "$set" in *-tail | *-both | scale*) ;; *)
    # What the bench wrote at the load of the old store, with the folder of this copy, and its disk as `run.sh` measures it.
    sed "s#$W/old-$set#$s#g" "$W/old-$set.ingest.json" > "$s.ingest.json"; (cd $R && node bench/fair-disk.mjs rest "$s.ingest.json" > /dev/null)
    MAGPIE_BENCH_RUNS=1 "$B/bench15" query "$D/$set" "$s" $V "$set" "$s.q.json" > "$O/$label.q.log" 2>&1; ok=$?
    [ $ok = 0 ] && ok=$(python3 -c 'import json,sys; q=json.load(open(sys.argv[1]))["queries"]; print(sum(1 for k in ["Q%d"%i for i in range(1,9)] if q[k].get("ok") is True or q[k].get("status")=="ok"))' "$s.q.json") ;;
  esac
  python3 - "$label" "$bin" "$set" "$ok" "$O/$label" "$*" << 'P' >> "$O/upgrades.jsonl"
import json, sys
label, bin_, set_, ok, o, env = sys.argv[1:7]
c, s = json.load(open(o + ".check.json")), json.load(open(o + ".sample.json"))
try: r = json.load(open(o + ".out.json"))
except ValueError: r = {}
print(json.dumps({"label": label, "bin": bin_, "set": set_, "env": env, "queries_right_of_8": json.loads(ok), **s, "source_bytes": c["sourceBytes"], "tail_bytes": c["tailBytes"], "tail_records": c["tailRecords"], "need_bytes": c["needBytes"],
                  "spans": r.get("spans"), "scores": r.get("scores"), "traces": r.get("traces"), "seconds": r.get("seconds")}))
P
  tail -n 1 "$O/upgrades.jsonl" | cut -c1-700
  [ "${KEEP:-0}" = 1 ] || rm -rf "$s" "$s".*
}

# auto <label> <program> <set> [NAME=value ...]: a server with --upgrade auto on a copy of the old store, cold: the time to the
# first answer (503), to the first 200, the write that is refused until then, and when each shown step began.
auto() {
  local label=$1 bin=$2 set=$3; shift 3
  local s=$W/run
  rm -rf "$s" "$s".*; cp -a --reflink=always "$W/old-$set" "$s"
  cold
  env "$@" python3 "$J/auto.py" "$s" "$label" "$bin" "$set" "$B/$bin" "$O/$label.log" >> "$O/auto.jsonl"
  tail -n 1 "$O/auto.jsonl" | cut -c1-900
  rm -rf "$s" "$s".*
}
