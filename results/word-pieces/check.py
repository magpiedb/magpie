"""Check every row, then print the tables of WORD-PIECES. No data files needed."""
from pathlib import Path
from itertools import product
import json
import re
import sys

if not __debug__:
    sys.exit("Run without -O to check the evidence.")
root = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent
sets = ['small', 'real-wildchat', 'real-lmcache-new', 'real-swe-smith']
kinds = ['word', 'word_trace', 'word_user', 'word_hour', 'word_common',
         'word_miss', 'and_kind', 'or_words', 'not_kind']
modes = ['count', 'newest50', 'threaded_count']
five = [('word', 'count'), ('word_common', 'count'), ('word_miss', 'newest50'),
        ('and_kind', 'count'), ('not_kind', 'count')]
stores = json.loads((root / 'stores.json').read_text())
all_rows = set(product(sets, kinds, modes, [0, 1]))
focus = {r for r in all_rows if r[1:3] in five}
results = {}
for b in ['base', 'adaptive', 'probe', 'join', 'serial', 'shape', 'count']:
    rows = {}
    for line in (root / (b + '.jsonl')).read_text().splitlines():
        v = json.loads(line)
        id_ = (v['set'], v['kind'], v['mode'], v['pieces'])
        assert id_ not in rows and v['cases'] == 8 and b == v['binary']
        rows[id_] = v
        if b not in ('shape', 'count'):
            assert v['many'] - v['one'] >= 10**9 and v['n'] > 0
            assert v['warm'] == (v['many'] - v['one']) // v['n']
        if b == 'count':
            assert v['repeats'] == 15 and len(v['probes']) == 15
            assert all(len(t) == 2 and min(t) >= 0 for t in v['probes'].values())
        if b == 'shape':
            st = stores[id_[0]]['store'][str(id_[-1])]
            assert not any(st['deleted'])
            assert len(v['shape']) == 8 * len(st['segments'])
            assert sorted(r[0] for r in v['shape']) == sorted(st['segments'] * 8)
            for size, live, a, w, c, z, *hist in v['shape']:
                assert size == live == sum(hist) and len(hist) == 16
                assert not any(n for i, n in enumerate(hist) if i & 3 == 3 or i & 12 == 12)
                assert [a, w, c, z] == [sum(n for i, n in enumerate(hist) if i & bit)
                                       for bit in (1, 2, 4, 8)]
        for key in ('answer', 'input'):
            assert re.fullmatch('[0-9a-f]{64}', v[key])
            if b != 'base' or id_[-1]:
                ref = results.get('base', rows)[id_[:3] + (0,)]
                assert v[key] == ref[key], (b, id_, key)
    expected = all_rows if b in ('base', 'adaptive') else focus
    if b == 'serial':
        expected = {r for r in focus if r[1] == 'word_miss'}
    assert set(rows) == expected, (b, len(rows), len(expected))
    results[b] = rows


def value(b, s, k, m, i):
    return results[b][s, k, m, i]['warm']


def ratio(b, s, k, m):
    return value(b, s, k, m, 1) / value(b, s, k, m, 0)


def scope(s, k, m, i, name, field=1):
    v = results['count'][s, k, m, i]
    return v['probes'][name][field] / v['repeats']


for k, m in five:
    shape = [x for s in sets for x in results['shape'][s, k, m, 1]['shape']]
    print(k, 'nonempty list histogram', [sum(sum(y > 0 for y in x[2:6]) == i for x in shape)
                                        for i in range(5)],
          'one field only', sum(bool(sum(x[2:4])) != bool(sum(x[4:6])) for x in shape),
          'full', sum(x[0] in (sum(x[2:4]), sum(x[4:6])) for x in shape),
          'overlap', sum(sum(x[6 + i] for i in [5, 6, 9, 10]) for x in shape),
          'postings', sum(sum(x[2:6]) for x in shape))
    for s in sets:
        print(s, k, 'base off/on, adaptive off/on',
              *[value(b, s, k, m, i) for b in ('base', 'adaptive') for i in (0, 1)])
        print('lookups, opens, sum DF opened', *[scope(s, k, m, i, name, 0)
              for name in ('fst', 'open_list', 'postings_df') for i in (0, 1)])
        print('change in thousands', {name: round((scope(s, k, m, 1, name) -
              scope(s, k, m, 0, name)) / 1000, 1)
              for name in ('typed_refill', 'boxed_refill', 'fst', 'open_list', 'walk',
                           'boolean_setup', 'scan_answer', 'narrow', 'time_column', 'id_columns')})
for s in sets:
    for k in kinds:
        for side in (0, 1):
            assert results['base'][s, k, 'count', side]['answer'] == results['base'][s, k, 'threaded_count', side]['answer']
for b in ('base', 'adaptive'):
    print(b, 'above 1.20', sum(ratio(b, *r[:3]) > 1.20 for r in all_rows if r[-1]))
    for k in kinds:
        print(k, *['/'.join(f'{ratio(b, s, k, m):.3f}' for m in modes) for s in sets])
for group in (focus, all_rows):
    changes = [(value('adaptive', *r) / value('base', *r), r) for r in group if not r[-1]]
    print('pieces off', len(changes), 'increased', sum(x > 1 for x, _ in changes),
          'min', min(changes), 'max', max(changes))

follow = [json.loads(s) for s in (root / 'follow.jsonl').read_text().splitlines()]
order = [('serial', s, k, 'newest50', i) for s in sets[:2]
         for k in ('word', 'word_trace', 'word_user', 'word_hour') for i in (0, 1)]
order.extend((b, 'real-lmcache-new', k, 'threaded_count', 0)
             for k in ('word_user', 'word_trace')
             for b in ('adaptive', 'base', 'base', 'adaptive', 'adaptive', 'base'))
assert len(follow) == len(order)
for v, (b, *key) in zip(follow, order):
    assert [v[x] for x in ('binary', 'set', 'kind', 'mode', 'pieces')] == [b, *key]
    ref = results['base'][tuple(key)]
    assert all(v[k] == ref[k] for k in ('input', 'answer', 'cases'))
    assert v['many'] - v['one'] >= 10**9 and v['n'] > 0
    assert v['warm'] == (v['many'] - v['one']) // v['n']
    print('repeat', b, *key, v['warm'])
