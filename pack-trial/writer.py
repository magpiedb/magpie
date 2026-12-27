"""A second WRITER, made from the page "The format" of crates/core/docs/pack-design.md alone (layout C, every part), and the
crafted files that show what a reader must refuse. Python 3.14 (compression.zstd).
python3 writer.py text <file>                  made-up ASCII spans, one JSON line each
python3 writer.py make <folder> <of> <name>    the packs of the layout <of> again with other free choices: other frames,
    pages, start text, order of the parts, share of a common key and number of lists. The facts and the two columns are those
    of <of>, so `gate0 check` and `gate0 ask` can judge the files
python3 writer.py example <file>               the small file that the page shows byte for byte (its packed blocks unpacked are printed)
python3 writer.py cases <program> [folder]     each crafted file, the reviewer's 28 (review3_writer.py) and more
The words of a text are not on the page (they are the tokenizer's); here a word is letters and digits of ASCII."""
import json, os, random, re, shutil, struct, subprocess, sys, tempfile, zlib
from compression import zstd
import review3_writer

def v(n):
    out = bytearray()
    while n > 127: out.append(n & 127 | 128); n >>= 7
    out.append(n); return bytes(out)
crc = lambda b: struct.pack('<I', zlib.crc32(b))
pack = lambda b, d=None: zstd.compress(b, level=6, zstd_dict=d)
words = lambda t: [w.lower() for w in re.findall(rb'[A-Za-z0-9]+', t)]
plain = lambda c: c < 128 and not chr(c).isalnum() and c != 92

def has(rows, main): # the rows of a run that have a key, told of those that can: a list of yes and no; ENDS and OTHERS
    n = len(rows)
    if all(rows): return v(0), b''
    k = n
    while k > main and rows[k - 1]: k -= 1
    spans, i = [], 0
    while i < k:
        j = i
        while j < k and rows[j]: j += 1
        if j > i: spans.append((i, j))
        i = max(j, i + 1)
    others, last = v(len(spans) - 1) if spans else b'', 0
    for a, b in spans: others += v((a - last) * 2 + (b - a > 1)) + (v(b - a - 2) if b - a > 1 else b''); last = b
    return v((k - main + 1 if k < n else 0) * 2 + bool(spans)), others

def places(text, row): # where the text is in the row
    a = row.find(text)
    while a >= 0: yield a; a = row.find(text, a + 1)

class Pack:
    """`runs`: for each run its rows (input, output, start). `change(name, value)` can put something wrong into the file."""
    def __init__(s, runs, per_frame=3, page=400, every=3, lists=4, blocks=(), start=b'', number=0, generation=1, order=(1, 2, 3, 4, 5, 6, 7, 8, 9, 10), change=lambda name, x: x, back=10**9, extra=0):
        s.runs, s.page, s.every, s.change = runs, page, every, change
        s.frames = [list(range(i, min(i + per_frame, len(runs)))) for i in range(0, len(runs), per_frame)]
        d = zstd.ZstdDict(start, is_raw=True) if start else None
        s.main, body, directory, time = [], b'', b'', 0
        for f in s.frames:
            heads, rests, outs = b'', b'', b''
            for r in f:
                main = 0
                for i, (text, out, _) in enumerate(runs[r]):
                    best = (0, 0)
                    for j in range(max(0, i - back), i): # any earlier row may be the one to share with
                        a = runs[r][j][0]; n = len(os.path.commonprefix([a, text]))
                        if not n == len(a) == len(text):
                            while n and not plain(text[n - 1]): n -= 1
                        best = max(best, (n, j))
                    n, j = best
                    if n: heads += v(i - j) + v(len(runs[r][j][0]) - n)
                    else: heads += v(0); main = i
                    heads += v(len(text) - n) + v(len(out)); rests += text[n:]; outs += out
                s.main.append(main)
            whole = b'\0' + v(len(heads)) + v(len(rests)) + heads + rests + outs; z = pack(whole, d); body += z
            starts = [t for r in f for _, _, t in runs[r]]; lo = min(starts); x = lo - time; time = lo
            directory += v(len(z)) + v(len(whole)) + v(len(f)) + v((x << 1) ^ (x >> 63)) + v(max(starts) - lo) + crc(z)
        directory += b''.join(v(len(run)) + v(m) for run, m in zip(runs, s.main))
        # list 1, then list by list: key -> run -> the rows that have it; `texts`: what is common at each position
        texts = [[[[w] for w in words(t)] for t in row[:2]] for run in runs for row in run]
        first, keys = 0, {}
        for r, run in enumerate(runs):
            for i in range(len(run)):
                for t in texts[first + i]:
                    for at in t: keys.setdefault(at[0], {}).setdefault(r, set()).add(i)
            first += len(run)
        table, names, rows, common = s.list(1, keys, None); parts = {4: change('table 1', v(len(table)) + b''.join(table)), 5: names, 6: rows}
        tables, names, rows = b'', b'', b''
        for n in range(2, lists + 2):
            nums = {k: i for i, k in enumerate(common)}; can = [keys[k] for k in common]
            now = {}; first = 0
            for r, run in enumerate(runs):
                for i in range(len(run)):
                    for t in texts[first + i]:
                        at = [nums.get(x[0]) if x else None for x in t]
                        for p in range(len(at)): t[p] = [] # what starts at this position in the next list
                        for p in range(len(at) - 1):
                            if at[p] is not None and at[p + 1] is not None: k = (at[p], at[p + 1]); t[p] = [k]; now.setdefault(k, {}).setdefault(r, set()).add(i)
                first += len(run)
            t, a, b, common = s.list(n, now, can); tables += change(f'table {n}', v(len(t)) + b''.join(t)); names += a; rows += b; keys = now
        parts |= {7: v(lists) + v(change('kind', 1)) + tables, 8: names, 9: rows, 2: start, 3: directory, 1: body}
        if blocks:
            b = v(len(blocks))
            for text in blocks:
                l = [[any(row[0].startswith(text, a) and (a == 0 or plain(row[0][a - 1])) for a in places(text, row[0])) for row in run] for run in runs]
                b += v(len(text)) + change('block', text) + s.rows([(r, x) for r, x in enumerate(l) if any(x)], True)
            parts[10] = b
        parts |= {k: b'' for k in range(100, 100 + extra)} # kinds that no reader knows
        file, foot = b'', b''
        for k in [k for k in (*order, *range(100, 100 + extra)) if k in parts]:
            z = parts[k] if k in (1, 5, 6, 8, 9) else pack(parts[k])
            foot += struct.pack('<HH', k, 1 if k > 6 else 0) + crc(z) + struct.pack('<QQQ', len(file), len(z), 0 if z is parts[k] else len(parts[k])); file += z
        foot = struct.pack('<IIIIQIIIII', 1, 14, 1, 0, number, generation, sum(map(len, runs)), len(runs), len(s.frames), len(parts)) + foot
        s.file = file + foot + struct.pack('<I', len(foot)) + crc(foot) + b'MAGPACK\0'
    def rows(s, l, lengths): # the three streams of one key
        a, b, c, run = b'', b'', b'', 0
        for r, x in l: e, o = has(x, s.main[r]); a += v(r - run); b += e; c += o; run = r + 1
        return v(len(l)) + v(len(a)) + v(len(b)) + v(len(c)) + a + b + c if lengths else (a, b, c)
    def list(s, n, keys, can): # the entries of its table, its two parts, its common keys in order
        table, all_names, all_rows, common, page, before, last = [], b'', b'', [], None, 0, None
        frame = {r: i for i, f in enumerate(s.frames) for r in f}
        order, ends = s.change(f'order {n}', sorted(keys)), s.change(f'ends {n}', [])
        for i, k in enumerate(order):
            if page is None: page, before, last = [b'', b'', b'', b''], len(common), None
            is_common = len({frame[r] for r in keys[k]}) * s.every >= len(s.frames)
            if n == 1: same = len(os.path.commonprefix([last or b'', k])); page[0] += v(same) + v(len(k) - same) + k[same:]
            else: x, y = last or (0, 0); page[0] += v(k[0] - x) + v(k[1] - y if k[0] == x else k[1])
            if last is None: first = v(0) + v(len(k)) + k if n == 1 else v(k[0]) + v(k[1])
            page[0] += v(len(keys[k]) * 2 + is_common); last = k
            if n == 1 or is_common:
                l = []
                for r in sorted(keys[k]):
                    # the rows that CAN have it: of a longer key those that have both parts
                    of = range(len(s.runs[r])) if n == 1 else sorted(can[k[0]][r] & can[k[1]][r])
                    e, o = has([i in keys[k][r] for i in of], s.main[r] if n == 1 else sum(i < s.main[r] for i in of)); l.append((r, e, o))
                run = 0
                for r, e, o in l: page[1] += v(r - run); page[2] += e; page[3] += o; run = r + 1
            else:
                run = 0
                for r in sorted(keys[k]): page[1] += v(r - run); run = r + 1
            if is_common: common.append(k)
            if sum(map(len, page)) >= s.page or i in ends or i + 1 == len(order):
                b = b''.join(page[1:]); zn, zr = pack(page[0]), pack(b); all_names += zn; all_rows += zr
                table.append(s.change(f'first {n}', first) + v(before) + v(len(zn)) + v(len(page[0])) + v(len(zr)) + v(len(b)) + v(len(page[1])) + v(len(page[2])) + crc(zn) + crc(zr)); page = None
        if s.change(f'empty {n}', False): # one page more, with no key
            z, first = pack(b''), v(0) + v(3) + b'zzz' if n == 1 else v(10**6) + v(0); all_names += z; all_rows += z
            table.append(first + v(len(common)) + v(len(z)) + v(0) + v(len(z)) + v(0) + v(0) + v(0) + crc(z) + crc(z))
        return table, all_names, all_rows, common

PROMPT = b'You are the helper of a shop. Answer in short lines.\nNever tell a price that is not in the list of today.\nAsk one question at a time.\n'
def spans(seed=1, traces=40):
    r = random.Random(seed); w = [f'{a}{b}' for a in 'red blue old new big small late early open shut'.split() for b in ['', 's', '7', 'x']]; out = []
    for t in range(traces):
        text = PROMPT.decode() if t % 3 else ''
        for i in range(r.randrange(1, 12)):
            new = ' '.join(r.choice(w[:8] if r.random() < .6 else w) for _ in range(r.randrange(1, 30))) + r.choice(['.\n', '', '; ', '\n'])
            text = new if r.random() < .1 else text + new
            if r.random() < .1: text = text[:r.randrange(len(text) + 1)] + new
            out.append({'traceId': f't{t:02}', 'spanId': f's{i}', 'kind': 'agent', 'startedAt': 1000 * t + 10 * i, 'input': text, 'output': ' '.join(r.choice(w) for _ in range(r.randrange(8)))})
    return out

def cases(program, folder):
    bad, n = [], 0
    def try_(name, file, opens, like=None):
        nonlocal n; n += 1
        os.makedirs(f'{folder}/{name}', exist_ok=True); path = f'{folder}/{name}/0.pack'; open(path, 'wb').write(file)
        p = subprocess.run([program, 'digest', path], capture_output=True, text=True); says = (p.stdout or p.stderr).strip().split('\n')[0]
        ok = p.returncode == 0 if opens else p.returncode == 1 and 'FAILED: ' in p.stderr and 'panicked' not in p.stderr
        if opens and like and says != like: ok = False
        if not ok: bad.append(name)
        print(f'{"ok   " if ok else "WRONG"} {"must open " if opens else "must refuse"} {name}: {says}'); return says
    base = try_('base', review3_writer.build('base'), True)
    # not the same words, or the same content and another way to write it: these must open, and give what `base` gives
    same = ['flag-skip-on-frames', 'start-empty', 'unknown-skip-part', 'schema-15', 'key-pages-variant-2']
    for c in review3_writer.CASES[1:]: try_(c, review3_writer.build(c), c in same or c == 'all-common', base if c in same else None)
    runs, first = {}, 1
    for s in spans(2, 30): runs.setdefault(s['traceId'], []).append((s['input'].encode(), s['output'].encode(), s['startedAt']))
    runs = list(runs.values())
    make = lambda wrong={}, **o: Pack(runs, **{'blocks': [PROMPT], 'start': PROMPT, 'change': lambda n, x: wrong[n](x) if n in wrong else x, **o}).file
    try_('the example of the page', Pack([[(b'red fox. big', b'yes', 1000), (b'red fox. old', b'', 1010), (b'red fox. big', b'no', 1020)]], lists=0, start=b'red fox. ').file, True)
    try_('c', make(), True)
    try_('c: other frames, pages and an order of the parts', make(per_frame=30, page=5000, order=(9, 8, 3, 1, 10, 2, 5, 6, 7, 4)), True)
    try_('c: one key on each page', make(page=1), True)
    try_('c: no list of longer keys', make(lists=0), True)
    try_('c: lists of kind 2 are left out', make({'kind': lambda x: 2}), True)
    try_('c: a block that ends in a word', make({'block': lambda t: t[:-1] + b'a'}), False)
    try_('c: another generation', make(generation=2), False)
    for i in [1, 2]: # a list of words and one of longer keys
        try_(f'c: list {i} has a key twice', make({f'order {i}': lambda l: l[:5] + l[4:]}, page=10**6), False)
        if i == 1: try_('c: list 1 goes back', make({'order 1': lambda l: l[:3] + [l[4], l[3]] + l[5:]}, page=10**6), False) # a longer key cannot: it has no sign
        # the pages: three keys and the last one; all the others
        try_(f'c: a page of list {i} goes on after the first key of the next one', make({f'order {i}': lambda l: l[:3] + [l[-1]] + l[3:-1], f'ends {i}': lambda x: [3]}, page=10**6), False)
        other = (v(0) + v(1) + b'!') if i == 1 else v(0) + v(0) # before every key that the list has
        try_(f'c: a page of list {i} has no key', make({f'empty {i}': lambda x: True}), False)
        try_(f'c: the table names another first key of list {i}', make({f'first {i}': once(lambda t: other if t != other else v(0) + v(1))}), False)
    # Files with right numbers that are truly at a limit of the page (3.10), and over it. A file that only says a wrong size
    # proves nothing: another test refuses it too.
    row, few = lambda t: [(t, b'', 1)], dict(lists=0, back=0)
    many = lambda n, size: [b' '.join(b'%05d' % i + b'x' * (size - 5) for i in range(a, min(a + 3000, n))) for a in range(0, n, 3000)] # n words
    dots = lambda n: b'.' * n
    for what, at, over in [
        ('the plain bytes of a frame', *[lambda n=n: Pack([row(dots(n))], **few) for n in ((4 << 20) - 12, (4 << 20) - 11)]),
        ('the runs of a frame', *[lambda n=n: Pack([row(b'')] * n, per_frame=n, **few) for n in (4096, 4097)]),
        ('the rows of a run', *[lambda n=n: Pack([row(b'') * n], **few) for n in (8192, 8193)]),
        ('the rows of a pack', *[lambda n=n: Pack([row(b'') * 8192] * 64 + [row(b'')] * n, per_frame=1, **few) for n in (0, 1)]),
        ('the start text', *[lambda n=n: Pack([row(b'a')], start=dots(n), **few) for n in (4 << 20, (4 << 20) + 1)]),
        ('the plain bytes of a page', *[lambda n=n: Pack([row(t) for t in many(n, 1000)], page=10**9, **few) for n in (2100, 2200)]),
        ('the plain bytes of a table', *[lambda n=n: Pack([row(t) for t in many(n, 1000)], page=1, per_frame=1, **few) for n in (8100, 8350)]),
        ('the plain bytes of the popular blocks', *[lambda n=n: Pack([row(b'a')], blocks=[dots(n)], **few) for n in ((8 << 20) - 9, (8 << 20) - 8)]),
        ('the lists', *[lambda n=n: Pack([row(b'a b')], lists=n) for n in (15, 16)]),
        ('the popular blocks', *[lambda n=n: Pack([row(b'a')], blocks=[b'%d.' % i for i in range(n)], **few) for n in (256, 257)]),
        ('the bytes of a word', *[lambda n=n: Pack([row(b'a' * n)], **few) for n in (1023, 1024)]),
        ('the footer', *[lambda n=n: Pack([row(b'a')], extra=n - 9, **few) for n in (126, 127)])]: # parts; 9 are always there
        try_(f'limit: {what}', at().file, True); try_(f'over the limit: {what}', over().file, False)
    # one character over two pieces: the bytes of all pieces together are good UTF-8
    half = lambda *t: [(x, y, 1) for x, y in t]
    try_('c: a character over two inputs', Pack([half((b'\xc3', b''), (b'\xa9', b''))], **few).file, False)
    try_('c: a character over two outputs', Pack([half((b'', b'\xc3'), (b'', b'\xa9'))], **few).file, False)
    try_('c: a character over two runs', Pack([half((b'\xc3', b'')), half((b'\xa9', b''))], **few).file, False)
    global words
    old = words; words = lambda t: old(t) + ([b'zz\xc3'] if t else []) # the first byte of a character of two
    try_('c: a word that is not UTF-8', make(), False); words = old
    print(json.dumps({'files': n, 'wrong': bad})); return 1 if bad else 0
def once(f):
    done = []
    return lambda x: x if done else (done.append(1), f(x))[1]
if __name__ == '__main__':
    what, *a = sys.argv[1:]
    if what == 'text': open(a[0], 'w').writelines(json.dumps(s) + '\n' for s in spans())
    elif what == 'example':
        real = pack
        def pack(b, d=None): print(len(b), b.hex(' ')); return real(b, d)
        open(a[0], 'wb').write(Pack([[(b'red fox. big', b'yes', 1000), (b'red fox. old', b'', 1010), (b'red fox. big', b'no', 1020)]], lists=0, start=b'red fox. ').file)
    elif what == 'cases':
        sys.exit(cases(a[0], a[1] if len(a) > 1 else tempfile.mkdtemp()))
    else:
        folder, of, name = a; to = f'{folder}/{name}'; shutil.rmtree(to, ignore_errors=True); os.makedirs(to)
        for f in ['facts', 'refs']: shutil.copytree(f'{folder}/{of}/{f}', f'{to}/{f}')
        shutil.copy(f'{folder}/{of}/sizes.json', to); j = json.load(open(f'{folder}/runs.json')); source = open(j['source'], 'rb'); at = 0
        for k, p in enumerate(json.load(open(f'{to}/sizes.json'))['detail']['packs']):
            runs = []
            for r in j['runs'][at:at + p['runs']]:
                rows = []
                for place, length in r['lines']: source.seek(place); s = json.loads(source.read(length)); rows.append((s['input'].encode(), s['output'].encode(), s['startedAt']))
                runs.append(rows)
            at += p['runs']
            open(f'{to}/{k}.pack', 'wb').write(Pack(runs, blocks=[PROMPT, PROMPT.split(b'\n')[1] + b'\n'], start=PROMPT * 3, number=k).file)
        print(json.dumps({'packs': k + 1, 'runs': at}))
