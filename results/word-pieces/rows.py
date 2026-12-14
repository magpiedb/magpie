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


NESTED = ('and_groups', 'or_user', 'or_kind')  # two groups of words; a user, a kind next to an OR of words


def cell(x, most):
    return f"{mean(x):6.2f} {max(x):5.2f} {sum(v > most for v in x):4}"


# Of each kind of query: the mean, the highest and how many rows are over the line.
for one, title in ((True, 'ONE SEGMENT ON BOTH SIDES'), (False, 'AS LOADED (other segments on the two sides)')):
    for mode in ('count', 'newest50', 'threaded_count'):
        part = [r for r in rows if r['set'].endswith('-one') == one and r['mode'] == mode]
        kinds = list(dict.fromkeys(r['kind'] for r in part))
        print(f"{title}, {mode}: mean, highest, rows over 1.10 (off: 1.02)")
        print(f"  {'':18}{'rows':>4}   on/off before       on/off now          off now/before      on now/before")
        for name, some in [(k, [k]) for k in kinds] + [('ALL FLAT', [k for k in kinds if k not in NESTED]), ('ALL NESTED', NESTED)]:
            of = [r for r in part if r['kind'] in some]
            ways = (('before_on', 'before_off', 1.10), ('on', 'off', 1.10), ('off', 'before_off', 1.02), ('on', 'before_on', 1.02))
            print(f"  {name:18}{len(of):4}  " + '   '.join(cell([r[a] / r[b] for r in of], most) for a, b, most in ways))

want = sys.argv[1:] == ['all']
print('\nset, kind, mode, seed: before off/on, now off/on, off now/before, on/off before, on/off now' + ('' if want else ' (rows over a line)'))
for r in sorted(rows, key=lambda r: -r['on'] / r['off']):
    if want or r['on'] / r['off'] > 1.10 or r['off'] / r['before_off'] > 1.02:
        print(f"{r['set']} {r['kind']} {r['mode']} {r['seed']}: {r['before_off']:,}/{r['before_on']:,} {r['off']:,}/{r['on']:,} {r['off'] / r['before_off']:.2f} {r['before_on'] / r['before_off']:.2f} {r['on'] / r['off']:.2f}")
