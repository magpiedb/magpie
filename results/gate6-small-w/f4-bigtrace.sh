#!/bin/sh
# The W of the gate 6 row F4 (G6-D-NEW-3): untimed runs of `magpie-stress bigtrace --workload repeated-history` (row
# I1: ONE trace of 30,000 and of 100,000 spans, each span its parent's message again and one of its own) at the
# constant W and at smaller ones (the hidden flag --writer-bytes), with the counts that show the premise of F4: the one
# trace ALONE did not fit in W (its tables and the growth it was refused), in the write of every size. The dry sizes of
# bench/gate6/dry-run.sh (300 and 1,000 spans of 1 MB) too. COUNTS ONLY: the runs share a busy machine, their times
# are not results and are not kept.
# usage (one heavy job): ~/magpie-work-notes/slot.sh results/gate6-small-w/f4-bigtrace.sh <bin dir> <out.json>
set -eu
BIN=$1; OUT=$2
WORK=$(mktemp -d "${TMPDIR:-/tmp}/g6-f4.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
run() { # <name> <pieces: on|off> <W, or 0 for the constant W> [<more arguments of bigtrace>]
  name=$1; pc=$2; w=$3; shift 3
  if [ "$pc" = on ]; then set -- --pieces "$@"; fi
  if [ "$w" != 0 ]; then set -- --writer-bytes "$w" "$@"; fi
  code=0
  "$BIN/magpie-stress" bigtrace --workload repeated-history "$@" --work-dir "$WORK/$name" --out "$WORK/$name.json" > "$WORK/$name.log" 2>&1 || code=$?
  echo "$name $code" >> "$WORK/exits"
  rm -rf "$WORK/$name"
}
for w in 0 4194304 8388608 16777216; do run "protocol-on-$w" on $w; done
run protocol-off-8388608 off 8388608
for w in 0 16384 65536 131072 262144; do run "dry-on-$w" on $w --sizes 300,1000 --span-mb 1; done
run dry-off-131072 off 131072 --sizes 300,1000 --span-mb 1
python3 -I - "$WORK" "$OUT" <<'PY' || { trap - EXIT; echo "the summary failed: the runs are kept in $WORK" >&2; exit 1; }
import json, sys, pathlib
work, out = pathlib.Path(sys.argv[1]), sys.argv[2]
ALONE = 'tables stopped: the trace alone did not fit in W (its tables and the growth it was refused)'
exits = dict(line.split() for line in (work / 'exits').read_text().splitlines())
runs = []
for name in exits:
    v = json.loads((work / f'{name}.json').read_text())
    traces = []
    for t in v['traces']:
        w = t['write']
        b = w['budget']['w']
        traces.append({'spans': t['spans'], 'pass': w['pass'], 'w': {k: b[k] for k in ['limit', 'high', 'late', 'forced']}, 'tables': b['tables'],
                       'tables_stopped': b['counts']['tables stopped: no room for what they learn'], 'stopped_alone': b['counts'][ALONE],
                       'cached_traces_evicted': b['counts']['cached traces evicted for room'], 'commits_asked_for_room': b['counts']['commits asked for room'],
                       'texts_with_a_pointer': w['writer_counts']['pieces']['texts with a pointer'],
                       'disk_bytes': w['disk_bytes'], 'text_bytes_written': w['text_bytes_written'],
                       'store_bytes_per_byte_written': round(w['disk_bytes'] / w['text_bytes_written'], 4)})
    runs.append({'run': name, 'exit': int(exits[name]), 'pass': v['pass'], 'pieces': v['pieces'], 'writer_bytes': v.get('writer_bytes'),
                 'sizes': v.get('sizes'), 'span_mb': v.get('span_mb'), 'default_sizes': v.get('default_sizes'), 'traces': traces})
json.dump({'what': 'Untimed bigtrace runs with repeated history at the constant W (writer_bytes null) and at smaller W through the hidden flag (G6-D-NEW-3). '
                   'stopped_alone: the count of the ledger "' + ALONE + '"; tables.largest_at_a_stop: the bytes of the tables of the one trace when it stopped. '
                   'A run with pieces on fails (pass false) when the trace made no text with a pointer. Counts and bytes only; generated data.',
           'command': 'results/gate6-small-w/f4-bigtrace.sh <bin dir> <out.json>', 'runs': runs}, open(out, 'w'), indent=1)
print(f'{len(runs)} runs -> {out}')
PY
