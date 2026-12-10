#!/bin/bash
# The scale run on its machine (bench/ec2/README.md "The scale run"). Started by `aws.sh start` as a systemd unit,
# as root (it empties the OS cache before a cold reopen).
#
#   scale-run.sh calib <sha12> <threads>...   10 M spans of 1 KB once per thread count; the fastest load is written
#                                             to out/calib-<sha12>.best
#   scale-run.sh plan <sha12> <threads>       the steps: 100 M, 300 M and 1 B spans of 1 KB, then one run of 5 KB
#                                             spans as large as the disk and the time allow; stops at the first step
#                                             that fails, or when the time left before the dead-man switch is short
#
# Each step: `magpie-scale run --keep` (load, counts, the checked queries, the 8-thread mix), the bytes of the store
# (file lengths and allocated), a cold reopen (OS cache emptied) and a warm one (`magpie-scale reopen`: writer, then
# read-only), the counts of each reopen against the truth of the run, then the store is deleted. One JSON line per
# step in out/scale-run-<sha12>.jsonl, the logs next to it. STEPS="name:spans:bytes ..." replaces the plan (a dry
# run); spans `auto` = as many as the disk and the time allow, at most MAX_AUTO. SCALE_FLAGS="--merge-threads 4" adds
# flags to every `magpie-scale run` (ANU-91: the load with Tantivy's old 4 merge threads against the default).
set -uo pipefail
MODE=$1 C=$2
shift 2
O=/mnt/nvme/out W=/mnt/nvme/work S=/mnt/nvme/src-$C
BIN=/mnt/nvme/bin/magpie-scale-$C
J=$O/scale-run-$C.jsonl NOTE=$O/scale-run-$C.notes
MAX_RSS_GB=${MAX_RSS_GB:-40}         # the watchdog of the harness: anonymous memory (RssAnon), of 64 GiB
MARGIN_S=${MARGIN_S:-2700}           # kept before the dead-man switch: fetch the results, then delete everything
MAX_AUTO=${MAX_AUTO:-100000000}
DEADMAN_MIN=$(awk -F= '/^deadmanMinutes=/ {print $2}' $O/machine.env)
GIB=1073741824
[ -x "$BIN" ] || { echo "no binary $BIN" >&2; exit 2; }
mkdir -p "$W"
cd "$S" || exit 2

note() { echo "$(date -u +%FT%TZ) $*" | tee -a "$NOTE" >&2; }
left_s() { echo $(( DEADMAN_MIN * 60 - $(cut -d. -f1 /proc/uptime) - MARGIN_S )); }
free_b() { df -B1 --output=avail /mnt/nvme | tail -1 | tr -d ' '; }

# step <name> <spans> <span bytes> <threads> [label]: one run, kept, measured, reopened, deleted. 0 = all checks right.
step() {
  local name=$1 spans=$2 sb=$3 thr=$4 label=${5:-step}
  local store=$W/$name out=$O/scale-$name-$C.json log=$O/scale-$name-$C.log rc
  [ -n "$name" ] && [ ! -e "$store" ] || { note "$name: store folder exists"; return 2; }
  note "$name: start, $spans spans of $sb B, $thr threads, $(( $(free_b) / GIB )) GiB free, $(( $(left_s) / 60 )) min left"
  /usr/bin/time -v -o "$O/time-$name-$C.txt" "$BIN" run --spans "$spans" --span-bytes "$sb" --threads "$thr" --name "$name" \
    --store "$store" --out "$out" --keep --max-rss-gb "$MAX_RSS_GB" ${SCALE_FLAGS:-} > "$log.stdout" 2> "$log"
  rc=$?
  local alloc apparent files
  alloc=$(du -s -B1 "$store" 2> /dev/null | cut -f1) apparent=$(du -s -b "$store" 2> /dev/null | cut -f1)
  files=$(find "$store" -type f 2> /dev/null | wc -l)
  if [ $rc -ne 0 ]; then
    note "$name: run FAILED, exit $rc: $(jq -r '.aborted // empty' "$out" 2> /dev/null) $(grep -m1 -E 'ERROR|FAIL|WATCHDOG' "$log")"
    jq -cn --arg n "$name" --arg l "$label" --argjson rc $rc --arg why "$(jq -r '.aborted // empty' "$out" 2> /dev/null)" \
      '{step: $n, label: $l, ok: false, exit: $rc, aborted: $why}' >> "$J"
    [ $rc -eq 3 ] || rm -rf "$store"   # exit 3: the watchdog deleted it
    return 1
  fi
  sync
  echo 3 > /proc/sys/vm/drop_caches
  "$BIN" reopen --store "$store" --out "$O/reopen-cold-$name-$C.json" > /dev/null 2>> "$log"; local rc1=$?
  "$BIN" reopen --store "$store" --out "$O/reopen-warm-$name-$C.json" > /dev/null 2>> "$log"; local rc2=$?
  local alloc2; alloc2=$(du -s -B1 "$store" | cut -f1)
  rm -rf "$store"
  # the counts of every open against the truth of the run
  local ok
  ok=$(jq -n --slurpfile r "$out" --slurpfile c "$O/reopen-cold-$name-$C.json" --slurpfile w "$O/reopen-warm-$name-$C.json" \
    '$r[0].ok and ([$c[0], $w[0]] | all(.writer.spans == $r[0].truth.spans and .writer.traces == $r[0].truth.traces
      and .read_only.spans == $r[0].truth.spans and .read_only.traces == $r[0].truth.traces))' 2> /dev/null || echo false)
  [ $rc1 -eq 0 ] && [ $rc2 -eq 0 ] || ok=false
  jq -cn --arg n "$name" --arg l "$label" --argjson ok "$ok" --argjson alloc "${alloc:-0}" --argjson app "${apparent:-0}" \
    --argjson alloc2 "${alloc2:-0}" --argjson files "$files" --slurpfile r "$out" \
    --slurpfile c "$O/reopen-cold-$name-$C.json" --slurpfile w "$O/reopen-warm-$name-$C.json" \
    --arg maxrss "$(awk -F': ' '/Maximum resident/ {print $2}' "$O/time-$name-$C.txt")" '
    $r[0] as $x | {step: $n, label: $l, ok: $ok, spans: $x.truth.spans, traces: $x.truth.traces, raw_bytes: $x.raw_bytes,
      threads: $x.flags.threads, ingest_s: $x.ingest_seconds, spans_per_s: $x.ingest_spans_per_sec, mib_per_s: $x.ingest_mb_per_sec,
      file_bytes: $x.disk_bytes, du_apparent: $app, du_alloc: $alloc, du_alloc_after_reopen: $alloc2, files: $files,
      alloc_bytes_per_span: ($alloc / $x.truth.spans), segments: $x.segments, peak_anon_mb: $x.peak_anon_mb, peak_rss_mb: $x.peak_rss_mb,
      time_max_rss_kb: ($maxrss | tonumber? // null), queries_ok: ([$x.queries[] | .ok] | all), mix_failures: $x.concurrency.failures,
      reopen_cold: $c[0], reopen_warm: $w[0]}' >> "$J"
  note "$name: done ok=$ok, $(jq -r '"\(.ingest_spans_per_sec|floor) spans/s, \(.disk_bytes) file bytes"' "$out"), $alloc allocated"
  [ "$ok" = true ]
}

case $MODE in
  calib)
    best=0 bt=0
    for t in "$@"; do
      step "calib-t$t" 10000000 1000 "$t" calib || { note "calibration with $t threads failed: stop"; exit 1; }
      r=$(jq -r '.ingest_spans_per_sec | floor' "$O/scale-calib-t$t-$C.json")
      [ "$r" -gt "$best" ] && best=$r bt=$t
    done
    echo "$bt" > "$O/calib-$C.best"
    note "calibration: best $bt threads ($best spans/s)"
    ;;
  plan)
    thr=$1
    plan=${STEPS:-"100m-1k:100000000:1000 300m-1k:300000000:1000 1b-1k:1000000000:1000 5k:auto:5000"}
    rate=$(jq -r '.ingest_spans_per_sec' "$O/scale-calib-t$thr-$C.json" 2> /dev/null || echo 50000)
    mibs=$(jq -r '.ingest_mb_per_sec' "$O/scale-calib-t$thr-$C.json" 2> /dev/null || echo 50)
    for s in $plan; do
      IFS=: read -r name spans sb <<< "$s"
      if [ "$spans" = auto ]; then
        # as large as the harness's disk rule allows (1.5 x raw + 25 GiB free), with 20 GiB more, in steps of 10 M
        spans=$(awk -v f="$(free_b)" -v b="$sb" -v g=$GIB -v m="$MAX_AUTO" 'BEGIN { n = (f - 45 * g) / (1.5 * b); n = int(n / 1e7) * 1e7; if (n > m) n = m; print (n < 0 ? 0 : n) }')
        [ "$spans" -ge 10000000 ] || { note "$name: skipped: the disk has room for under 10 M spans of $sb B"; continue; }
        name="$((spans / 1000000))m-$((sb / 1000))k"
      fi
      # the time it needs, from the last load rate (bytes per second for a new span size), x 1.3, plus 15 min
      if [ "$sb" = 1000 ]; then need=$(awk -v n="$spans" -v r="$rate" 'BEGIN { print int(n / r * 1.3 + 900) }')
      else need=$(awk -v n="$spans" -v b="$sb" -v r="$mibs" 'BEGIN { print int(n * b / (r * 1048576) * 1.3 + 900) }'); fi
      if [ "$need" -gt "$(left_s)" ]; then
        note "$name: skipped: it needs about $((need / 60)) min, $(( $(left_s) / 60 )) min are left before the dead-man switch (less ${MARGIN_S}s for the cleanup)"
        jq -cn --arg n "$name" --argjson need "$need" --argjson left "$(left_s)" '{step: $n, ok: null, skipped: "time", need_s: $need, left_s: $left}' >> "$J"
        continue
      fi
      step "$name" "$spans" "$sb" "$thr" || { note "$name failed: the plan stops here"; exit 1; }
      rate=$(jq -r '.ingest_spans_per_sec' "$O/scale-$name-$C.json")
      mibs=$(jq -r '.ingest_mb_per_sec' "$O/scale-$name-$C.json")
    done
    note "plan done"
    ;;
  *) sed -n '2,/^set -uo/p' "$0" | sed '$d'; exit 2 ;;
esac
