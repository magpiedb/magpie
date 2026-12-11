#!/bin/sh
# The W values of the gate 6 rows F3 and F4 (G6-D-NEW-3): untimed loads of the generated data sets with pieces on,
# at the constant W and at smaller ones (the hidden hook: MAGPIE_BENCH_WRITER_BYTES), and the counts that show the
# premise of each row. COUNTS ONLY: the loads run on a busy machine, their times are not results and are not kept.
# usage (one heavy job): ~/magpie-work-notes/slot.sh results/gate6-small-w/run.sh <bin dir> <data root> <out.json>
#   <data root>/small and <data root>/heavy: made by node bench/gen.mjs small|heavy (the macOS word list)
set -eu
BIN=$1; DATA=$2; OUT=$3
WORK=$(mktemp -d "${TMPDIR:-/tmp}/g6-small-w.XXXXXX")
trap 'rm -rf "$WORK"' EXIT
run() { # <name> <command> <data> <W or 0>
  if [ "$4" = 0 ]; then
    MAGPIE_BENCH_PIECES=1 "$BIN/magpie-bench" "$2" "$DATA/$3" "$WORK/$1" zstd9-b1048576 > "$WORK/$1.out" 2> "$WORK/$1.err"
  else
    MAGPIE_BENCH_PIECES=1 MAGPIE_BENCH_WRITER_BYTES=$4 "$BIN/magpie-bench" "$2" "$DATA/$3" "$WORK/$1" zstd9-b1048576 > "$WORK/$1.out" 2> "$WORK/$1.err"
  fi
  rm -rf "$WORK/$1"
}
for w in 0 1048576 524288; do run "small-live-$w" live small $w; done
for w in 0 262144 1048576 8388608 33554432; do run "heavy-ingest-$w" ingest heavy $w; done
python3 -I - "$WORK" "$OUT" <<'PY'
import json, sys, pathlib
work, out = pathlib.Path(sys.argv[1]), sys.argv[2]
back = ['traces loaded from the index (gate 3d: a trace that was not in the cache learns its table again)',
        'traces not loaded: over a limit (the weighted cache, the table limit, the recipe numbers, the bytes held at once, the own text read), or copies of one span on a pick of the summary']
rows = []
for f in sorted(work.glob('*.ingest.json')):
    v = json.loads(f.read_text())
    b, p = v['budget'], v['writer_counts']['pieces']
    rows.append({'run': f.name[:-len('.ingest.json')], 'writer_bytes': v.get('writer_bytes'), 'raw_bytes': v['raw_bytes'], 'disk_bytes': v['disk_bytes'],
                 'spans': v['spans'], 'came_back': sum(p[k] for k in back), 'pointer_pieces': p['pointer pieces'], 'new_pieces': p['new pieces'],
                 'texts_whole_trace_does_not_share': p['texts written whole because the trace does not share'],
                 'texts_whole_hour_plain': p['texts written whole because the hour is PLAIN'],
                 'pieces_not_learned': p['pieces the table did not learn (it holds TABLE_LIMIT entries)'],
                 'w': {k: b['w'][k] for k in ['limit', 'high', 'late', 'forced']}, 'w_counts': b['w']['counts'],
                 'words_high': b['words']['high'], 'reload_high': b['reload']['high']})
json.dump({'what': 'Untimed loads with pieces on at the constant W (writer_bytes null) and at smaller W through the hidden hook (G6-D-NEW-3). came_back: traces evicted for room that came back (loaded again, or not loaded: over a limit). Counts and bytes only; generated data (bench/gen.mjs, macOS word list).',
           'command': 'results/gate6-small-w/run.sh <bin dir> <data root> <out.json>', 'runs': rows}, open(out, 'w'), indent=1)
print(f'{len(rows)} runs -> {out}')
PY
