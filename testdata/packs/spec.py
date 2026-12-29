"""A second reader, made from section 3 of crates/core/docs/pack-design.md alone (format 1): it shows that the page is complete.
It tests every rule that the page gives to a reader, and what only the source can show: the rows and the times.
python3 spec.py <folder> <layout>   reads 0.pack .. and compares every row with the source, and prints the sums of the lists,
which must be those of `gate0 check`. Python 3.14 (compression.zstd). It prints numbers only."""
import json, os, struct, sys, zlib
from compression import zstd
folder, layout = sys.argv[1:]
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
own = f'{folder}/{layout}/runs.json' # after a purge a layout has its own runs
source = json.load(open(own if os.path.exists(own) else f'{folder}/runs.json')); lines = open(source['source'], 'rb'); plan = []
for r in source['runs']: plan += r['lines']
empty = same = word_rows = key_rows = only_runs = n_blocks = total = 0
for k in range(10**6):
    try: f = open(f'{folder}/{layout}/{k}.pack', 'rb').read()
    except FileNotFoundError: break
    n, crc = struct.unpack('<II', f[-16:-8]); assert f[-8:] == b'MAGPACK\0'; foot = f[-16 - n:-16]; assert zlib.crc32(foot) == crc
    fmt, schema, tok, start_in, pid, gen, rows, runs, frames, parts = struct.unpack('<IIIIQIIIII', foot[:44]); assert (fmt, tok, start_in, pid) == (1, 1, 0, k) and schema in (15, 16) and gen in (1, 2)
    assert n <= 4096 and n == 44 + 32 * parts and frames <= runs <= rows <= 1 << 19
    P, at = {}, 0
    for i in range(parts):
        kind, flags, c, place, length, plain = struct.unpack('<HHIQQQ', foot[44 + 32 * i:][:32]); assert place == at and zlib.crc32(f[at:at + length]) == c and flags in (0, 1) and kind not in P and (flags or kind <= 10); P[kind] = (place, length, c, plain); at += length
    assert at == len(f) - 16 - n
    one = lambda kind: block(f[P[kind][0]:][:P[kind][1]], P[kind][2], P[kind][3])
    d, start = B(one(3)), one(2); assert start[:4] != b'\x37\xa4\x30\xec' and P[2][3] <= 4 << 20; start = zstd.ZstdDict(start, is_raw=True) if start else None; F, t = [], 0
    for _ in range(frames): z, p, q, lo, w = (d.v() for _ in range(5)); t += (lo >> 1) ^ -(lo & 1); F.append((z, p, q, t, t + w, d.u32()))
    R, a = [], 0
    for _ in range(runs): q, m = d.v(), d.v(); assert m < q <= 8192; R.append((a, q, m)); a += q
    assert a == rows and d.end() and all(p <= 4 << 20 and 0 < q <= 4096 for _, p, q, *_ in F) and sum(x[0] for x in F) == P[1][1]
    # the texts
    at, r = P[1][0], 0
    for z, p, q, lo, hi, c in F:
        b = B(block(f[at:at + z], c, p, start)); at += z; mask = b.cut(1)[0]; assert mask < 8; h, t = b.v(), b.v(); head, tails, outs = B(b.cut(h)), B(b.cut(t)), B(b.b[b.i:]); times = []
        for first, count, main in R[r:r + q]:
            inputs, roots = [], []
            for i in range(count):
                dist = head.v()
                if dist: up = inputs[i - dist]; c = head.v(); assert c <= len(up); keep = up[:len(up) - c]
                else: keep = b''; roots.append(i)
                x, y = head.v(), head.v(); assert not keep or plain_sign(keep[-1]) or (keep == up and x == 0)
                keep.decode(); inputs.append(keep + tails.cut(x)); out = outs.cut(y); text = inputs[-1].decode() + out.decode()
                assert not any(bit & ~mask and sign in text for bit, sign in ((1, 'ß'), (1, 'ẞ'), (2, 'İ'), (4, '\u212a')))
                place, length = plan[total]; total += 1
                if length == 0: assert text == '' and gen == 2; empty += 1; continue # a row with no document, after a purge
                lines.seek(place); s = json.loads(lines.read(length)); times.append(s['startedAt'])
                assert inputs[-1] == s['input'].encode() and out == s['output'].encode(); same += 1
            assert roots[-1] == main
        assert head.end() and tails.end() and outs.end() and (not times or lo <= min(times) and max(times) <= hi); r += q
    # the lists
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
            if x & 1: commons.append(has)
        assert all(x.end() for x in s)
    assert t.end() and at == [P[5][1], P[6][1]]
    t, at = B(one(7)), [0, 0]; depth = t.v(); assert t.v() == 1
    for _ in range(depth):
        after = []
        last = (-1, 0)
        for key, before, names, s in pages(t, f, P[8], P[9], at, lambda t: (t.v(), t.v())):
            assert before == len(after) and not names.end(); x = y = 0; new = True
            while not names.end():
                a = names.v(); y = y + names.v() if a == 0 else names.v(); x += a; c = names.v(); run, has = 0, {}
                assert last < (x, y) and (not new or (x, y) == key); last, new = (x, y), False
                for _ in range(c >> 1):
                    run += s[0].v()
                    if c & 1:
                        both = sorted(set(commons[x][run]) & set(commons[y][run])); main = R[run][0] + R[run][2]
                        has[run] = positions(s[1].v(), s[2], both, sum(i < main for i in both)); key_rows += len(has[run])
                    else: only_runs += 1
                    run += 1
                if c & 1: after.append(has)
            assert all(x.end() for x in s)
        commons = after
    assert t.end() and at == [P[8][1], P[9][1]]
    if 10 in P:
        b = B(one(10))
        for _ in range(b.v()):
            text = b.cut(b.v()); q, l = b.v(), [b.v() for _ in range(3)]; s = [B(b.cut(x)) for x in l]; run = 0; n_blocks += 1
            assert plain_sign(text[-1])
            for _ in range(q): run += s[0].v(); a, m, main = R[run]; positions(s[1].v(), s[2], range(a, a + m), main); run += 1
            assert all(x.end() for x in s)
        assert b.end()
print(json.dumps({'packs': k, 'rows_equal_to_the_source': same, 'empty_rows': empty, 'word_rows': word_rows, 'rows_of_longer_keys': key_rows, 'runs_of_keys_with_no_rows': only_runs, 'popular_blocks': n_blocks}))
