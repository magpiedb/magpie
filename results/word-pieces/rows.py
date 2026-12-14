"""The tables of F175 from pass.jsonl: the instructions of each search row, before (main 2b3bfda5) and with the word pass.

    python3 -I results/word-pieces/rows.py          # the summary and the rows over the lines
    python3 -I results/word-pieces/rows.py all      # every row

A row is one data set, one kind of query, one way to ask it and one seed: eight queries. The numbers are instructions of one
query in a warm process. `off` and `on` are stores with no pieces and with pieces. Sets with `-one`: the same stores
with their segments joined into one. `answer` is the hash of the eight answers; all four stores and builds gave it."""
import json, math, pathlib, sys

rows = [json.loads(l) for l in (pathlib.Path(__file__).parent / 'pass.jsonl').read_text().splitlines()]
keys = [(r['set'], r['kind'], r['mode'], r['seed']) for r in rows]
assert len(set(keys)) == len(keys), 'a row is there twice'


def mean(x):
    return math.exp(sum(map(math.log, x)) / len(x))


def line(name, x, most):
    print(f"  {name:34} mean {mean(x):.3f}  highest {max(x):.2f}  over {most}: {sum(v > most for v in x)} of {len(x)}")


for one, title in ((False, 'AS LOADED (other segments on the two sides)'), (True, 'ONE SEGMENT ON BOTH SIDES')):
    for mode in ('count', 'newest50', 'threaded_count'):
        part = [r for r in rows if r['set'].endswith('-one') == one and r['mode'] == mode]
        if not part:
            continue
        print(f'{title}, {mode}')
        line('off: now / before', [r['off'] / r['before_off'] for r in part], 1.02)
        line('before: on / off', [r['before_on'] / r['before_off'] for r in part], 1.10)
        line('now: on / off', [r['on'] / r['off'] for r in part], 1.10)
        line('on now / off before', [r['on'] / r['before_off'] for r in part], 1.10)

want = sys.argv[1:] == ['all']
print('\nset, kind, mode, seed: before off/on, now off/on, off now/before, on/off before, on/off now' + ('' if want else ' (rows over a line)'))
for r in sorted(rows, key=lambda r: -r['on'] / r['off']):
    if want or r['on'] / r['off'] > 1.10 or r['off'] / r['before_off'] > 1.02:
        print(f"{r['set']} {r['kind']} {r['mode']} {r['seed']}: {r['before_off']:,}/{r['before_on']:,} {r['off']:,}/{r['on']:,} {r['off'] / r['before_off']:.2f} {r['before_on'] / r['before_off']:.2f} {r['on'] / r['off']:.2f}")
