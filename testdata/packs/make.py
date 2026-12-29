"""Makes the pack files of crates/core/tests/pack_read.rs (ANU-157, gate 1) with the second writer of the trial.

    python3.14 testdata/packs/make.py          (from the repo root; Python 3.14 for compression.zstd)

It writes, into this folder:
  cases/NN-<name>.pack   every crafted file of `writer.py cases` (the 28 of review3_writer.py and more)
  cases.json             for each: its name in writer.py, must it open, must it read as `base` reads
  normal/<name>.pack     normal packs of writer.py, with other free choices each
  normal/<name>.json     what the second reader reads in a pack: every row, every list, every block. A set of rows
                         (or of runs) is a text of ranges: "0-5 9 12-14". A row is the bytes and the first 16 hex
                         digits of the SHA-256 of its input, then the same of its output
  normal.json            for each normal pack the file of what is read in it (two packs with other pages read the same)

The second reader is `spec.py`, next to this file (as `writer.py` and `review3_writer.py`: the three were written
from the format page alone, in the trial of the design, and moved here when the trial left the branch). It is a script that prints sums only, so `read` below is its reading code
with a result that is kept. The unchanged spec.py is run over every normal pack too (`spec` in the json: its sums),
and its sums must be the sums of what `read` gave: else this script fails.
Made-up text only. The packed bytes depend on the version of zstd, so a new run can change the files."""
import hashlib, json, os, re, shutil, struct, subprocess, sys, tempfile, zlib
here = os.path.dirname(os.path.abspath(__file__)); trial = here; sys.path.insert(0, here)
from compression import zstd
import writer

# ---- the crafted files ----
def cases():
    """Runs `writer.cases` with no program to judge the files: what it expects is taken from the lines it prints."""
    class Run:
        n = 0
        def __init__(s, unique): s.unique = unique
        def __call__(s, *a, **k):
            Run.n += 1
            return type('P', (), {'returncode': 0, 'stdout': f'x{Run.n if s.unique else ""}', 'stderr': ''})
    def run(unique):
        lines, folder, real = [], tempfile.mkdtemp(), subprocess.run
        subprocess.run, writer.print = Run(unique), lambda *a: lines.append(a[0]) # writer.py starts the program with it
        try: writer.cases('none', folder)
        finally: subprocess.run = real
        out = []
        for l in lines[:-1]: # the last line is the sum
            m = re.fullmatch(r'(ok   |WRONG) (must open |must refuse) (.*): x\d*', l); assert m, l
            out.append((m[3], m[2] == 'must open ', m[1]))
        return folder, out
    folder, first = run(False)
    # With another answer for each file, the files that must read as `base` are the ones that "must open" and are WRONG.
    other, second = run(True); shutil.rmtree(other)
    assert [x[:2] for x in first] == [x[:2] for x in second]
    shutil.rmtree(f'{here}/cases', ignore_errors=True); os.makedirs(f'{here}/cases')
    out = []
    for i, ((name, opens, _), (_, _, judged)) in enumerate(zip(first, second)):
        file = f'{i:02}-' + re.sub(r'[^a-z0-9]+', '-', name.lower()).strip('-') + '.pack'
        shutil.copy(f'{folder}/{name}/0.pack', f'{here}/cases/{file}')
        out.append({'file': file, 'name': name, 'opens': opens, 'as_base': opens and judged == 'WRONG'})
    shutil.rmtree(folder)
    json.dump(out, open(f'{here}/cases.json', 'w'), indent=0, ensure_ascii=False); open(f'{here}/cases.json', 'a').write('\n')
    return len(out)

# ---- the second reader, with a result ----
class B: # bytes that are read from the front
    def __init__(s, b): s.b, s.i = b, 0
    def cut(s, n): assert s.i + n <= len(s.b); s.i += n; return s.b[s.i - n:s.i]
    def v(s):
        n = k = 0
        while True:
            c = s.b[s.i]; s.i += 1; n |= (c & 127) << k; k += 7
            if c < 128: assert (c or k == 7) and n < 1 << 64; return n
    def u32(s): return struct.unpack('<I', s.cut(4))[0]
    def end(s): return s.i == len(s.b)
def block(b, crc, plain, d=None): # one zstd frame, and nothing after it
    assert zlib.crc32(b) == crc and len(b) <= plain + (plain >> 8) + (max(0, (128 << 10) - plain) >> 11)
    z = zstd.ZstdDecompressor(d); p = z.decompress(b); assert z.eof and not z.unused_data and len(p) == plain; return p
plain_sign = lambda c: c < 128 and not chr(c).isalnum() and c != 92
def positions(e, others, can, m): # the rows of `can` that have the key; `m` of them are before the main tree
    if e == 0: return list(can)
    n, out = len(can), []
    if e & 1:
        at = 0
        for _ in range(others.v() + 1):
            x = others.v(); at += x >> 1; to = at + (others.v() + 2 if x & 1 else 1); out += can[at:to]; assert to <= n; at = to
    if e > 1: assert m + (e >> 1) - 1 < n; out += can[m + (e >> 1) - 1:]
    return out
def pages(t, f, names, rows, at, first):
    out = []
    for _ in range(t.v()):
        key = first(t); commons, zn, pn, zr, pr, c1, c2 = (t.v() for _ in range(7)); a, b = t.u32(), t.u32()
        n = block(f[names[0] + at[0]:][:zn], a, pn); r = block(f[rows[0] + at[1]:][:zr], b, pr); at[0] += zn; at[1] += zr
        out.append((key, commons, B(n), [B(r[:c1]), B(r[c1:c1 + c2]), B(r[c1 + c2:])]))
    return out
sha = lambda b: [len(b), hashlib.sha256(b).hexdigest()[:16]]
def ranges(l): # a rising list of numbers as a short text
    out, i = [], 0
    while i < len(l):
        j = i
        while j + 1 < len(l) and l[j + 1] == l[j] + 1: j += 1
        out.append(str(l[i]) if i == j else f'{l[i]}-{l[j]}'); i = j + 1
    return ' '.join(out)
def read(f, k):
    """spec.py, from the tail to the popular blocks, for one file. What it compares with a source is given back."""
    n, crc = struct.unpack('<II', f[-16:-8]); assert f[-8:] == b'MAGPACK\0'; foot = f[-16 - n:-16]; assert zlib.crc32(foot) == crc
    fmt, schema, tok, start_in, pid, gen, rows, runs, frames, parts = struct.unpack('<IIIIQIIIII', foot[:44]); assert (fmt, tok, start_in, pid) == (1, 1, 0, k) and schema in (14, 15) and gen in (1, 2)
    assert n <= 4096 and n == 44 + 32 * parts and frames <= runs <= rows <= 1 << 19
    P, at = {}, 0
    for i in range(parts):
        kind, flags, c, place, length, plain = struct.unpack('<HHIQQQ', foot[44 + 32 * i:][:32]); assert place == at and zlib.crc32(f[at:at + length]) == c and flags in (0, 1) and kind not in P and (flags or kind <= 10); P[kind] = (place, length, c, plain); at += length
    assert at == len(f) - 16 - n
    one = lambda kind: block(f[P[kind][0]:][:P[kind][1]], P[kind][2], P[kind][3])
    d, start = B(one(3)), one(2); assert start[:4] != b'\x37\xa4\x30\xec' and P[2][3] <= 4 << 20; out = {'id': pid, 'generation': gen, 'start': start.decode('latin-1')}
    start = zstd.ZstdDict(start, is_raw=True) if start else None; F, t = [], 0
    for _ in range(frames): z, p, q, lo, w = (d.v() for _ in range(5)); t += (lo >> 1) ^ -(lo & 1); F.append((z, p, q, t, t + w, d.u32()))
    R, a = [], 0
    for _ in range(runs): q, m = d.v(), d.v(); assert m < q <= 8192; R.append((a, q, m)); a += q
    assert a == rows and d.end() and all(p <= 4 << 20 and 0 < q <= 4096 for _, p, q, *_ in F) and sum(x[0] for x in F) == P[1][1]
    out['runs'] = [list(x) for x in R]; out['frames'] = []; out['texts'] = []
    # the texts
    at, r = P[1][0], 0
    for z, p, q, lo, hi, c in F:
        b = B(block(f[at:at + z], c, p, start)); at += z; mask = b.cut(1)[0]; assert mask < 8; h, t = b.v(), b.v(); head, tails, outs = B(b.cut(h)), B(b.cut(t)), B(b.b[b.i:])
        out['frames'].append({'runs': q, 'earliest': lo, 'latest': hi, 'mask': mask, 'plain': p})
        for first, count, main in R[r:r + q]:
            inputs, roots = [], []
            for i in range(count):
                dist = head.v()
                if dist: up = inputs[i - dist]; c = head.v(); assert c <= len(up); keep = up[:len(up) - c]
                else: keep = b''; roots.append(i)
                x, y = head.v(), head.v(); assert not keep or plain_sign(keep[-1]) or (keep == up and x == 0)
                keep.decode(); inputs.append(keep + tails.cut(x)); o = outs.cut(y); text = inputs[-1].decode() + o.decode()
                assert not any(bit & ~mask and sign in text for bit, sign in ((1, 'ß'), (1, 'ẞ'), (2, 'İ'), (4, '\u212a')))
                out['texts'].append(sha(inputs[-1]) + sha(o))
            assert roots[-1] == main
        assert head.end() and tails.end() and outs.end(); r += q
    # the lists
    word_rows = key_rows = only_runs = 0; out['words'] = []; out['keys'] = []; out['blocks'] = []
    def first_word(t): assert t.v() == 0; return t.cut(t.v())
    t, at, commons = B(one(4)), [0, 0], []
    last = b''
    for key, before, names, s in pages(t, f, P[5], P[6], at, first_word):
        assert before == len(commons) and not names.end(); word = b''; new = True
        while not names.end():
            word = word[:names.v()]; word += names.cut(names.v()); x = names.v(); run, has = 0, {}
            assert last < word and len(word) <= 1023 and (not new or word == key); last, new = word, False; word.decode()
            for _ in range(x >> 1):
                run += s[0].v(); a, q, m = R[run]; has[run] = positions(s[1].v(), s[2], range(a, a + q), m); word_rows += len(has[run]); run += 1
            out['words'].append([word.decode(), len(commons) if x & 1 else None, ranges(sorted(i for l in has.values() for i in l))])
            if x & 1: commons.append(has)
        assert all(x.end() for x in s)
    assert t.end() and at == [P[5][1], P[6][1]]
    out['key_kind'] = None
    if 7 in P:
        t, at = B(one(7)), [0, 0]; depth = t.v(); out['key_kind'] = kind = t.v()
        for n in range(depth if kind == 1 else 0): # spec.py reads kind 1 only. A reader leaves another kind out (3.6)
            after = []
            last = (-1, 0)
            for key, before, names, s in pages(t, f, P[8], P[9], at, lambda t: (t.v(), t.v())):
                assert before == len(after) and not names.end(); x = y = 0; new = True
                while not names.end():
                    a = names.v(); y = y + names.v() if a == 0 else names.v(); x += a; c = names.v(); run, has, runs_of = 0, {}, []
                    assert last < (x, y) and (not new or (x, y) == key); last, new = (x, y), False
                    for _ in range(c >> 1):
                        run += s[0].v(); runs_of.append(run)
                        if c & 1:
                            both = sorted(set(commons[x][run]) & set(commons[y][run])); main = R[run][0] + R[run][2]
                            has[run] = positions(s[1].v(), s[2], both, sum(i < main for i in both)); key_rows += len(has[run])
                        else: only_runs += 1
                        run += 1
                    # a common key: its rows. Another key: its runs
                    out['keys'].append([n + 2, x, y, len(after) if c & 1 else None, ranges(sorted(i for l in has.values() for i in l) if c & 1 else runs_of)])
                    if c & 1: after.append(has)
                assert all(x.end() for x in s)
            commons = after
        assert kind != 1 or (t.end() and at == [P[8][1], P[9][1]])
    if 10 in P:
        b = B(one(10))
        for _ in range(b.v()):
            text = b.cut(b.v()); q, l = b.v(), [b.v() for _ in range(3)]; s = [B(b.cut(x)) for x in l]; run = 0; has = []
            assert plain_sign(text[-1])
            for _ in range(q): run += s[0].v(); a, m, main = R[run]; has += positions(s[1].v(), s[2], range(a, a + m), main); run += 1
            assert all(x.end() for x in s); out['blocks'].append([text.decode(), ranges(sorted(has))])
        assert b.end()
    out['sums'] = {'rows': len(out['texts']), 'word_rows': word_rows, 'rows_of_longer_keys': key_rows, 'runs_of_keys_with_no_rows': only_runs, 'popular_blocks': len(out['blocks'])}
    return out

# ---- the normal packs ----
def spec(file, runs):
    """The unchanged spec.py over one pack: it compares every row with the source lines, and prints its sums."""
    folder = tempfile.mkdtemp(); os.makedirs(f'{folder}/c'); shutil.copy(file, f'{folder}/c/0.pack'); lines, plan, at = b'', [], 0
    for run in runs:
        l = []
        for text, out, start in run:
            s = (json.dumps({'input': text.decode(), 'output': out.decode(), 'startedAt': start}) + '\n').encode(); l.append([len(lines), len(s)]); lines += s
        plan.append({'lines': l})
    open(f'{folder}/source.jsonl', 'wb').write(lines); json.dump({'source': f'{folder}/source.jsonl', 'runs': plan}, open(f'{folder}/runs.json', 'w'))
    p = subprocess.run([sys.executable, f'{trial}/spec.py', folder, 'c'], capture_output=True, text=True); assert p.returncode == 0, p.stderr
    shutil.rmtree(folder); return json.loads(p.stdout)
def runs_of(seed, traces):
    runs = {}
    for s in writer.spans(seed, traces): runs.setdefault(s['traceId'], []).append((s['input'].encode(), s['output'].encode(), s['startedAt']))
    return list(runs.values())
def normal():
    P, EXAMPLE = writer.PROMPT, [[(b'red fox. big', b'yes', 1000), (b'red fox. old', b'', 1010), (b'red fox. big', b'no', 1020)]]
    c = dict(blocks=[P], start=P)
    # Text that is not ASCII, with cuts next to characters of 2, 3 and 4 bytes, times before 1970, and a row with no text.
    # None of ß, ẞ, İ and the Kelvin sign: writer.py writes the mask 0, and spec.py tests the mask against the texts.
    utf8 = [[('caf\u00e9 \u00fcber. '.encode() + b'one', '\u65e5\u672c\u8a9e'.encode(), -5000), ('caf\u00e9 \u00fcber. '.encode() + 'zwei \U0001F600 x'.encode(), b'', -4000), (b'', b'', -3000)],
            [('\u00e9t\u00e9: a\n'.encode(), 'r\u00e9sum\u00e9'.encode(), 1 << 40), ('\u00e9t\u00e9: a\n'.encode() + '\u00e9t\u00e9 b'.encode(), b'ok', (1 << 40) + 7), ('\u00e9t\u00e9: a\n'.encode(), b'', (1 << 40) + 9)]]
    packs = {
        'example': (EXAMPLE, dict(lists=0, start=b'red fox. ')),
        'c': (runs_of(2, 30), c),
        'c-other-frames-pages-order': (runs_of(2, 30), dict(c, per_frame=30, page=5000, order=(9, 8, 3, 1, 10, 2, 5, 6, 7, 4))),
        'c-one-key-on-each-page': (runs_of(2, 30), dict(c, page=1)),
        'c-no-longer-lists': (runs_of(2, 30), dict(c, lists=0)),
        'c-lists-of-kind-2': (runs_of(2, 30), dict(c, change=lambda n, x: 2 if n == 'kind' else x)),
        'c-no-start-no-blocks': (runs_of(4, 12), dict(per_frame=1, lists=2)),
        'larger': (runs_of(7, 60), dict(blocks=[P, P.split(b'\n')[1] + b'\n'], start=P * 3, per_frame=4, page=300, every=4, lists=7)),
        'utf8': (utf8, dict(per_frame=1, lists=2, every=1, start='caf\u00e9 \u00fcber. '.encode())),
    }
    shutil.rmtree(f'{here}/normal', ignore_errors=True); os.makedirs(f'{here}/normal'); seen, table = {}, []
    for name, (runs, how) in packs.items():
        f = writer.Pack(runs, **how).file; open(f'{here}/normal/{name}.pack', 'wb').write(f)
        got = read(f, 0)
        assert got['texts'] == [sha(t) + sha(o) for run in runs for t, o, _ in run]
        if got['key_kind'] in (None, 1): # spec.py stops at lists of another kind
            got['spec'] = says = spec(f'{here}/normal/{name}.pack', runs); s = got['sums']
            assert (says['packs'], says['rows_equal_to_the_source'], says['empty_rows']) == (1, s['rows'], 0), says
            assert all(says[k] == s[k] for k in ('word_rows', 'rows_of_longer_keys', 'runs_of_keys_with_no_rows', 'popular_blocks')), (says, s)
        text = json.dumps(got, ensure_ascii=False, separators=(',', ':')) + '\n'
        if text not in seen: seen[text] = f'{name}.json'; open(f'{here}/normal/{name}.json', 'w').write(text)
        table.append({'file': f'{name}.pack', 'reads': seen[text]}); print(name, len(f), 'bytes', got['sums'])
    json.dump(table, open(f'{here}/normal.json', 'w'), indent=0); open(f'{here}/normal.json', 'a').write('\n')
    return len(packs)
if __name__ == '__main__':
    print(json.dumps({'crafted': cases(), 'normal': normal()}))
