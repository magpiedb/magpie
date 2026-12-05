"""The checks of bench/magpie/docstore-ab.sh (the A/B of the doc store levels). Rule 1: a time counts only with right
answers. A load whose answers are wrong, missing or unreadable, or whose result names other doc store levels than the
pair of its build, is a FAIL: its pair gets no time, no ratio and no bytes in summary.json.

  python3 docstore-ab.py files <store>.ingest.json                 bytes of the live files by index and kind (= L)
  python3 docstore-ab.py answers <answers.json> <spans> <traces>   exit 1 (the reason on stderr) unless right
  python3 docstore-ab.py summary <out> "<pairs>" "<profiles>" <rounds>
                                                                   summary.json and a table; exit 1 unless every pair
                                                                   of every profile has all its rounds right
Tested by bench/magpie/harness-test.sh.
"""
import collections, json, os, re, statistics, sys

QUERIES = [f'Q{i}' for i in range(1, 9)]
# The doc store part of the result's `settings` (bench/magpie/src/main.rs `doc_store_note`): the levels read from the
# store's two meta.json.
LEVELS = re.compile(r'Doc store: zstd level (\d+)[^;]*; traces index zstd (\d+)')


def files(ingest_json):
    ing = json.load(open(ingest_json))
    by = {'spans': collections.Counter(), 'traces': collections.Counter()}
    for f in ing['rest']['published']['named_files']:
        index = 'traces' if os.path.basename(os.path.dirname(f)) == 'traces' else 'spans'
        by[index][os.path.basename(f).rsplit('.', 1)[-1]] += os.stat(f).st_size
    total = sum(sum(c.values()) for c in by.values())
    L = ing['snap']['published_file_bytes']['bytes']
    if total != L:
        sys.exit(f'the live files add up to {total} bytes, L is {L}')
    json.dump({'L': L, 'by_index_and_kind': {k: dict(sorted(v.items())) for k, v in by.items()}}, sys.stdout, indent=1)


def wrong(answers_json, spans, traces):
    """None when the answers are right and name the levels (spans, traces); else the reason."""
    try:
        a = json.load(open(answers_json))
    except (OSError, ValueError) as e:
        return f'no readable answer file ({type(e).__name__})'
    q = a.get('queries') if isinstance(a, dict) else None
    if not isinstance(q, dict):
        return 'the answer file has no queries'
    missing = [k for k in QUERIES if k not in q]
    if missing:
        return f'no answer for {", ".join(missing)}'
    bad = [k for k in QUERIES if not isinstance(q[k], dict) or q[k].get('status') != 'ok']
    if bad:
        return f'wrong answer: {", ".join(bad)}'
    m = LEVELS.search(a.get('settings', ''))
    if not m:
        return 'the result does not name its doc store levels'
    if (int(m.group(1)), int(m.group(2))) != (int(spans), int(traces)):
        return f'the result names the levels {m.group(1)}/{m.group(2)}, its build is {spans}/{traces}'
    return None


def summary(out, pairs, profiles, rounds):
    rows, all_right = [], True
    for p in profiles:
        base = None
        for pair in pairs:
            s, t = pair.split('/')
            names = [f'{p}-s{s}-t{t}-r{r}' for r in range(1, rounds + 1)]
            failed = [n for n in names if os.path.exists(f'{out}/failed/{n}.ingest.json')]
            right = [n for n in names if os.path.exists(f'{out}/runs/{n}.ingest.json') and wrong(f'{out}/answers/{n}.json', s, t) is None]
            unchecked = [n for n in names if os.path.exists(f'{out}/runs/{n}.ingest.json') and n not in right]
            status = 'FAIL' if failed or unchecked else ('right' if len(right) == rounds else 'INCOMPLETE')
            row = {'profile': p, 'pair': pair, 'status': status, 'rounds_right': len(right), 'rounds_planned': rounds,
                   'failed_loads': failed + unchecked, 'ingest_seconds': None, 'median': None, 'best': None,
                   'median_ratio_to_first_pair': None, 'L_bytes': None, 'files_round_1': None}
            if status == 'right':
                ings = [json.load(open(f'{out}/runs/{n}.ingest.json')) for n in right]
                secs = [i['ingest_seconds'] for i in ings]
                row.update(ingest_seconds=secs, median=statistics.median(secs), best=min(secs),
                           L_bytes=sorted({i['snap']['published_file_bytes']['bytes'] for i in ings}),
                           files_round_1=json.load(open(f'{out}/runs/{names[0]}.files.json')))
                if pair == pairs[0]:
                    base = row['median']
                if base:
                    row['median_ratio_to_first_pair'] = row['median'] / base
            else:
                all_right = False
            rows.append(row)
    json.dump({'what': 'bench/magpie/docstore-ab.sh: bulk-load wall time (ingest_seconds) per (spans, traces) zstd level pair, '
                       'ratio of the medians to the first pair of PAIRS. A pair that is not `right` has no time (Rule 1).',
               'all_right': all_right, 'rows': rows}, open(f'{out}/summary.json', 'w'), indent=1)
    print(f"{'profile':14} {'pair':6} {'status':10} {'median s':>9} {'best s':>8} {'ratio':>6}  L bytes")
    for x in rows:
        if x['status'] == 'right':
            ratio = f"{x['median_ratio_to_first_pair']:6.3f}" if x['median_ratio_to_first_pair'] else '     -'
            print(f"{x['profile']:14} {x['pair']:6} {x['status']:10} {x['median']:9.1f} {x['best']:8.1f} {ratio}  {x['L_bytes']}")
        else:
            print(f"{x['profile']:14} {x['pair']:6} {x['status']:10} {'-':>9} {'-':>8} {'-':>6}  -   (no time: {x['failed_loads'] or 'rounds missing'})")
    return 0 if all_right else 1


if __name__ == '__main__':
    cmd = sys.argv[1] if len(sys.argv) > 1 else ''
    if cmd == 'files':
        files(sys.argv[2])
    elif cmd == 'answers':
        why = wrong(sys.argv[2], sys.argv[3], sys.argv[4])
        if why:
            sys.exit(why)
    elif cmd == 'summary':
        sys.exit(summary(sys.argv[2], sys.argv[3].split(), sys.argv[4].split(), int(sys.argv[5])))
    else:
        sys.exit(__doc__)
