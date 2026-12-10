#!/bin/bash
# A before/after run of bench/scale on the machine of the scale run (bench/ec2/README.md "The scale run"): two
# builds of magpie-scale (`aws.sh code` + `aws.sh build` for each) on ONE machine, steps one after another.
# Started by `aws.sh start` as a systemd unit, as root (it empties the OS cache before each query side).
#
#   scale-ab.sh load <sha12> <name> <spans> [flags]   load <spans> spans of 1 KB with that build into
#                                                     /mnt/nvme/work/<name>, kept; the checked queries of `run`
#                                                     follow in the same process (8 runs each); extra flags (for
#                                                     example --merge-threads 4) go to `magpie-scale run`
#   scale-ab.sh queries <name> <rounds> <shaA> <shaB> on the kept store <name>: <rounds> rounds, each a query-only
#                                                     run of build A and one of build B (the order flips every
#                                                     round: A B, B A, ...); OS cache emptied before each side
#   scale-ab.sh drop <name>                           delete the kept store
#
# Every run writes out/ab-<label>.json (the result of magpie-scale), .log, .stdout and time-<label>.txt
# (/usr/bin/time -v); one JSON line per run in out/scale-ab.jsonl; notes in out/scale-ab.notes.
set -uo pipefail
O=/mnt/nvme/out W=/mnt/nvme/work
J=$O/scale-ab.jsonl NOTE=$O/scale-ab.notes
MAX_RSS_GB=${MAX_RSS_GB:-40}
THREADS=${THREADS:-8}
mkdir -p "$W"
note() { echo "$(date -u +%FT%TZ) $*" | tee -a "$NOTE" >&2; }
bin() { local b=/mnt/nvme/bin/magpie-scale-$1; [ -x "$b" ] || { note "no binary $b"; exit 2; }; echo "$b"; }

# run1 <label> <sha12> <name> <spans> <query-only 0|1> [flags]
run1() {
  local label=$1 c=$2 name=$3 spans=$4 qo=$5; shift 5
  local b; b=$(bin "$c") || exit 2
  local out=$O/ab-$label.json log=$O/ab-$label.log rc t0 t1
  local q=(); [ "$qo" = 1 ] && q=(--query-only)
  note "$label: start ($c, store $name, $spans spans, query-only=$qo, flags: $*)"
  t0=$(date +%s)
  /usr/bin/time -v -o "$O/time-ab-$label.txt" "$b" run --spans "$spans" --span-bytes 1000 --threads "$THREADS" \
    --name "$name" --store "$W/$name" --out "$out" --keep --max-rss-gb "$MAX_RSS_GB" --conc-secs 0 "${q[@]}" "$@" \
    > "$log.stdout" 2> "$log"
  rc=$? t1=$(date +%s)
  local alloc files
  alloc=$(du -s -B1 "$W/$name" 2> /dev/null | cut -f1) files=$(find "$W/$name" -type f 2> /dev/null | wc -l)
  jq -cn --arg l "$label" --arg c "$c" --arg n "$name" --argjson qo "$qo" --argjson rc $rc --argjson s $((t1 - t0)) \
    --argjson alloc "${alloc:-0}" --argjson files "${files:-0}" --arg flags "$*" --slurpfile r "$out" '
    $r[0] as $x | {label: $l, code: $c, store: $n, query_only: ($qo == 1), flags: $flags, exit: $rc, wall_s: $s,
      ok: $x.ok, spans: $x.truth.spans, ingest_s: $x.ingest_seconds, spans_per_s: $x.ingest_spans_per_sec,
      du_alloc: $alloc, files: $files, segments: $x.segments,
      warm_median_ms: ([$x.queries | to_entries[] | {key, value: .value.warm_median_ms}] | from_entries)}' >> "$J" 2> /dev/null \
    || jq -cn --arg l "$label" --argjson rc $rc '{label: $l, exit: $rc, ok: false, note: "no result file"}' >> "$J"
  note "$label: exit $rc, $((t1 - t0)) s, ok=$(jq -r .ok "$out" 2> /dev/null)"
  return $rc
}

case ${1:-} in
  load)
    c=$2 name=$3 spans=$4; shift 4
    [ ! -e "$W/$name" ] || { note "load $name: the store exists"; exit 2; }
    run1 "load-$name-$c" "$c" "$name" "$spans" 0 "$@"
    ;;
  queries)
    name=$2 rounds=$3 a=$4 b=$5
    spans=$(jq -r '.truth.spans' "$(ls -t $O/ab-load-$name-*.json | head -1)")
    for r in $(seq 1 "$rounds"); do
      if [ $((r % 2)) = 1 ]; then order="$a $b"; else order="$b $a"; fi
      for c in $order; do
        sync; echo 3 > /proc/sys/vm/drop_caches
        run1 "q-$name-r$r-$c" "$c" "$name" "$spans" 1 || note "q-$name-r$r-$c: FAILED"
      done
    done
    note "queries $name: done"
    ;;
  drop) rm -rf "${W:?}/$2" && note "store $2 deleted" ;;
  *) sed -n '2,/^set -uo/p' "$0" | sed '$d'; exit 2 ;;
esac
