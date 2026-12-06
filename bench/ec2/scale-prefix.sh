#!/bin/bash
# The checks of a load that is stopped before its end (the scale run of 2026-12-05 was stopped for the owner's budget):
# `magpie-scale prefix` follows the running load, and when the load is gone it opens the store (the write log is
# applied), makes the truth of exactly the spans in it and runs the checked queries and the mix. Then the bytes of
# the store, a cold and a warm `reopen`, and one JSON line in the run's file. Started by `aws.sh start` while the
# load runs; it does nothing if the load ends by itself (its result file is there).
#   scale-prefix.sh <sha12> <name> <spans> <span bytes> <threads> <pid of the load> <binary with `prefix`>
set -uo pipefail
C=$1 N=$2 SPANS=$3 SB=$4 THR=$5 PID=$6 PB=$7
O=/mnt/nvme/out W=/mnt/nvme/work
store=$W/$N BIN=/mnt/nvme/bin/magpie-scale-$C J=$O/scale-run-$C.jsonl P=$O/scale-$N-prefix-$C.json
note() { echo "$(date -u +%FT%TZ) $*" >> "$O/scale-run-$C.notes"; }
/usr/bin/time -v -o "$O/time-$N-prefix-$C.txt" "$PB" prefix --spans "$SPANS" --span-bytes "$SB" --threads "$THR" --name "$N" \
  --store "$store" --out "$P" --follow "$O/scale-$N-$C.log" --pid "$PID" --load-out "$O/scale-$N-$C.json" \
  > "$O/scale-$N-prefix-$C.log.stdout" 2> "$O/scale-$N-prefix-$C.log"
rc=$?
if [ -f "$O/scale-$N-$C.json" ]; then note "$N: the load ended by itself; prefix exit $rc, nothing to do"; exit 0; fi
note "$N: stopped load, prefix check exit $rc: $(jq -c '{stopped_load, counts: .counts.ok, ok}' "$P" 2> /dev/null)"
alloc=$(du -s -B1 "$store" | cut -f1) apparent=$(du -s -b "$store" | cut -f1) files=$(find "$store" -type f | wc -l)
sync
echo 3 > /proc/sys/vm/drop_caches
"$BIN" reopen --store "$store" --out "$O/reopen-cold-$N-$C.json" > /dev/null 2>> "$O/scale-$N-prefix-$C.log"; rc1=$?
"$BIN" reopen --store "$store" --out "$O/reopen-warm-$N-$C.json" > /dev/null 2>> "$O/scale-$N-prefix-$C.log"; rc2=$?
ok=$(jq -n --slurpfile r "$P" --slurpfile c "$O/reopen-cold-$N-$C.json" --slurpfile w "$O/reopen-warm-$N-$C.json" \
  '$r[0].ok and ([$c[0], $w[0]] | all(.writer.spans == $r[0].truth.spans and .writer.traces == $r[0].truth.traces
    and .read_only.spans == $r[0].truth.spans and .read_only.traces == $r[0].truth.traces))' 2> /dev/null || echo false)
[ $rc -eq 0 ] && [ $rc1 -eq 0 ] && [ $rc2 -eq 0 ] || ok=false
jq -cn --arg n "$N-stopped" --argjson ok "$ok" --argjson alloc "$alloc" --argjson app "$apparent" --argjson files "$files" \
  --slurpfile r "$P" --slurpfile c "$O/reopen-cold-$N-$C.json" --slurpfile w "$O/reopen-warm-$N-$C.json" '
  $r[0] as $x | {step: $n, label: "stopped", ok: $ok, spans: $x.truth.spans, traces: $x.truth.traces, raw_bytes: $x.truth.raw_bytes,
    du_apparent: $app, du_alloc: $alloc, files: $files, alloc_bytes_per_span: ($alloc / $x.truth.spans),
    queries_ok: ([$x.queries[]? | .ok] | all), mix_failures: $x.concurrency.failures, first_open_after_the_stop: $x.first_open_after_the_stop,
    reopen_cold: $c[0], reopen_warm: $w[0]}' >> "$J"
note "$N: stopped load checked, ok=$ok, $alloc bytes allocated"
