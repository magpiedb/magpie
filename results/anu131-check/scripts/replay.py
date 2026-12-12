"""ANU-131: the replay. Takes the measured pieces of one traced load (stages.tsv, samples.json) and runs the pipeline
again on paper: one caller, one writer, one indexer, one store compressor per segment, the merge threads, the updater.
First with the measured lengths (it must give the measured wall clock), then with the pieces that a step of
docs/plans/LOAD-SPEED.md splits made shorter. usage: replay.py <trace dir> [<out.json>]

Rules of the pipeline, from the source: the caller reads and prepares a batch while the writer applies the one before;
the caller waits for a commit; the indexer takes documents while they come, sends blocks of 1 MiB to its compressor
(three wait at most), and at the commit writes its segment; merges start after the commit (or the merge) that started
them in the measured run, on their own threads; close waits for every merge."""
import bisect, collections as co, json, sys
from pathlib import Path
d = Path(sys.argv[1])
ev, role = co.defaultdict(list), {}
for line in open(d / 'stages.tsv'):
    f = line.rstrip('\n').split('\t')
    if f[0] == 'T': role[int(f[1])] = f[2]
    else: ev[f[2]].append((int(f[3]) / 1e9, int(f[4]) / 1e9, int(f[1]), int(f[5]), int(f[6])))
for v in ev.values(): v.sort()
T0, T1, *_ = ev['m.load'][0]
inside = lambda nm, a, b, tid=None: [e for e in ev.get(nm, []) if e[0] >= a - 1e-6 and e[1] <= b + 1e-6 and (tid is None or e[2] == tid)]
dur = lambda es: sum(e[1] - e[0] for e in es)

# shares of the CPU samples inside "write the terms of a segment" and inside "merge the terms"
smp = json.loads((d / 'samples.json').read_text())
def share(role_, stage):
    c = co.Counter()
    for r, s, p, n in smp['all']:
        if r == role_ and s == stage: c[p] += n
    t = sum(c.values()) or 1
    return {k: v / t for k, v in c.items()}
def field_parts(role_, stage):
    """dictionary, packing and the rest, and the share of the largest field in the dictionary work"""
    c = share(role_, stage)
    D, P = c.get('dictionary', 0), c.get('pack blocks (CRC, zstd 1)', 0)
    byf = co.Counter()
    for r, s, fl, p, n in smp['by_field']:
        if r == role_ and s == stage and p == 'dictionary': byf[fl] += n
    return {'D': D, 'P': P, 'R': 1 - D - P, 'Dmax': max(byf.values(), default=1) / (sum(byf.values()) or 1)}
FIN, MRG = field_parts('idxS', 'fin.inverted'), field_parts('mrgS', 'mg.field')
TEXT = share('idxS', 'ix.docs').get('text with positions', 0)
post_all = sum(e[3] for e in ev['acc.postings'] if role.get(e[2]) == 'idxS') / 1e9
docs_cpu = sum(dur([e]) for e in ev['ix.docs'] if role.get(e[2]) == 'idxS') - dur([e for e in ev.get('ix.wait', []) if role.get(e[2]) == 'idxS']) - dur(ev.get('st.send_wait', []))
TEXT_OF_POST = min(1.0, TEXT * docs_cpu / post_all) if post_all else 0

# the cycles: one per commit of the caller
commits = ev['m.commit']
cycles = []
prev = ev['m.open'][0][1]
for c0, c1, *_ in commits:
    reads = [x for x in ev['m.read'] if prev - 1e-6 <= x[0] < c0]
    writes = [x for x in ev['m.write'] if prev - 1e-6 <= x[0] < c0]
    segs = [s for s in ev['ix.docs'] if role.get(s[2]) == 'idxS' and prev - 1e-6 <= s[0] < c1]
    appl = [x for x in ev['w.apply'] if prev - 1e-6 <= x[0] < c1]
    batches = [[r[1] - r[0], w[1] - w[0] - dur(inside('c.room_wait', w[0], w[1]))] for r, w in zip(reads, writes)]
    app = [a[1] - a[0] - dur(inside('w.send_wait', a[0], a[1])) for a in appl]
    # the queue to the indexer holds 10,000 documents: once it is full, the writer waits a little for each document (waits
    # too short for the probe). The first 8 batches of a cycle never meet a full queue: their time is the work.
    if len(app) > 8: app = [min(x, sum(app[:8]) / 8) for x in app]
    one = lambda nm: dur(inside(nm, c0, c1))
    S = []
    for s in segs:
        tid = s[2]
        nxt = lambda nm: next((e for e in ev.get(nm, []) if e[2] == tid and e[0] >= s[1] - 1e-6), None)
        fin = nxt('ix.finalize')
        w = dur([e for e in ev.get('st.send_wait', []) if e[2] == tid and e[0] >= s[0] and e[1] <= s[1]])
        idle = dur([e for e in ev.get('ix.wait', []) if e[2] == tid and e[0] >= s[0] and e[1] <= s[1]])
        p, fa, st = (nxt(n)[3] / 1e9 for n in ('acc.postings', 'acc.fast', 'acc.store'))
        st = max(0, st - w)
        fs = inside('fin.store', fin[0], fin[1], tid)[0]
        zb = [e for e in ev['zc.block'] if s[0] <= e[0] and e[1] <= fs[1] + 1e-6 and e[4] == 0]
        S.append({'docs': s[3], 'postings': p, 'columns': fa, 'store': st, 'rest': max(0, s[1] - s[0] - w - idle - p - fa - st),
                  'sort': dur(inside('fin.sort_terms', fin[0], fin[1], tid)), 'inv': dur(inside('fin.inverted', fin[0], fin[1], tid)) - dur(inside('fin.sort_terms', fin[0], fin[1], tid)),
                  'fast': dur(inside('fin.fast', fin[0], fin[1], tid)), 'zclose': dur([e for e in ev['zc.close'] if fs[0] <= e[1] <= fs[1] + 1e-3][-1:]),
                  'after': (nxt('ix.deletes')[1] - nxt('ix.deletes')[0]) + (nxt('ix.add_segment')[1] - nxt('ix.add_segment')[0]), 'span': (s[0], fs[1]), 'tid': tid})
    pre = sum(one(n) for n in ('w.rebuild', 'w.facts', 'w.previews', 'w.sessions', 'w.rows', 'w.undo'))
    cycles.append({'batches': batches, 'apply': app, 'segs': S, 'pre': pre, 'traces': one('w.traces_prepare') + one('w.traces_commit'),
                   'post': one('w.spans_commit') + one('w.reload_spans') + one('w.reload_traces') + one('w.after'), 't': (prev, c0, c1)})
    prev = c1
# the blocks of each segment: by the thread that the indexer started (its compressor runs inside the segment's time; the
# compressors of merges run too, so take the blocks of the thread whose first block is nearest after the segment's start)
bythread = co.defaultdict(list)
for e in ev['zc.block']: bythread[e[2]].append(e)
closes = {e[2]: e for e in ev['zc.close']}
for c in cycles:
    for s in c['segs']:
        a, b = s['span']
        own = [t for t, es in bythread.items() if es[0][0] >= a and t in closes and abs(closes[t][1] - b) < 0.05]
        s['blocks'] = [e[1] - e[0] for e in bythread[own[0]]] if own else []
        s['own'] = len(own)

merges = []
done = []   # (end of the merge's updater task, index)
for a, b, tid, docs, parts in ev['mg.merge']:
    r = role.get(tid)
    g = lambda nm: dur(inside(nm, a, b, tid))
    merges.append({'role': r, 'a': a, 'b': b, 'docs': docs, 'inv': g('mg.field'), 'fast': g('mg.fast'), 'store': g('mg.store')})
    m = merges[-1]; m['rest'] = max(0, b - a - m['inv'] - m['fast'] - m['store'])
ends = [(m['b'], i) for i, m in enumerate(merges)]
for i, m in enumerate(merges):
    # what started it: the last commit or the last end of a merge of the same index before it
    com = [(c['t'][2], ('commit', k)) for k, c in enumerate(cycles) if c['t'][2] <= m['a'] + 0.02] + [(c['t'][1], ('flush', k)) for k, c in enumerate(cycles) if c['t'][1] <= m['a']]
    me = [(b, ('merge', j)) for b, j in ends if j != i and b <= m['a'] + 1e-3 and merges[j]['role'] == m['role'] and m['a'] - b < 0.15]
    t, why = max(me) if me else max(com) if com else (T0, ('start', 0))
    m['why'], m['lag'] = why, max(0, m['a'] - t)

def run(H=1, step=0, d_=None, p_=None, par=None, only_index=False):
    """step 0: as measured. H: the speed of work that is split over helpers (8: perfect); p_: of packed blocks;
    d_: of the dictionaries (None: perfect by field, so the largest field stays)."""
    h = lambda x: x / H
    pk = lambda x: x / (p_ or H) if step >= 4 else x
    def terms(x, sh):   # write or merge the terms of a segment
        if step < 2: return x
        D = x * sh['D'] * sh['Dmax'] if d_ is None else x * sh['D'] / d_
        return max(h(x * sh['R']) + pk(x * sh['P']) + (0 if d_ is None else D), D if d_ is None else 0)
    t = ev['m.open'][0][1] - T0
    writer = t; cend, fl, helper = [], [], 0.0
    for c in cycles:
        arrive = []
        for k, (rd, wr) in enumerate(c['batches']):
            t += rd + wr
            writer = max(writer, t) + (c['apply'][k] if k < len(c['apply']) else 0)
            arrive.append(writer)
        fl.append(t)
        idx = None
        for s in c['segs']:
            n = len(arrive)
            text = s['postings'] * TEXT_OF_POST if step >= 1 else 0
            exact = s['postings'] - text
            serial = exact + s['columns'] + s['store'] + s['rest']
            if step >= 5: serial = max(exact, s['columns'], s['store']) + s['rest']
            unit = max(serial, h(text)) if step >= 1 else serial + text
            unit = serial if step == 0 else unit
            # the blocks of the doc store: made evenly over the documents; at most three wait
            B = s['blocks']; nb = max(1, len(B)); z = 0.0; x = arrive[0] if idx is None else idx
            zs = []
            for j in range(nb):
                a = arrive[min(n - 1, int(j * n / nb))]
                x = max(x, a) + unit / nb
                if B:
                    if step >= 3:
                        # H compressors: a block waits for a free one
                        lane = min(range(H), key=lambda i: zs[-H:][i] if len(zs) >= H else 0) if len(zs) >= H else None
                        start = max(x, sorted(zs[-H:])[0] if len(zs) >= H else 0)
                        e = start + B[j]; zs.append(e)
                    else:
                        if len(zs) >= 4: x = max(x, zs[-4])
                        z = max(z, x) + B[j]; zs.append(z)
            x = max(x, arrive[-1])
            inv = (s['sort'] if step < 2 else h(s['sort'])) + terms(s['inv'], FIN)
            store = max([x] + zs)
            if step >= 5: x = max(x + inv, x + s['fast'], store + s['zclose'])
            else: x = max(x + inv + s['fast'], store) + s['zclose']
            idx = x + s['after']
        w = max(writer, t) + c['pre'] + c['traces']
        w = max(w, idx or 0) + c['post']
        t = writer = w; cend.append(t)
    # merges
    free = {'mrgS': [0.0] * 4, 'mrgT': [0.0] * 2}; mend = {}
    last = t
    order = sorted(range(len(merges)), key=lambda i: merges[i]['a'])
    for i in order:
        m = merges[i]; k, j = m['why']
        at = cend[j] if k == 'commit' else fl[j] if k == 'flush' else mend.get(j, 0) if k == 'merge' else 0
        ln = m['rest'] + m['fast'] + m['store'] + (terms(m['inv'], MRG) if m['role'] == 'mrgS' else m['inv'])
        f = free[m['role']]; q = min(range(len(f)), key=f.__getitem__)
        s0 = max(at + m['lag'], f[q]); f[q] = mend[i] = s0 + ln
        last = max(last, mend[i])
    return last, t
if __name__ == '__main__':
    base, lastc = run()
    wall = T1 - T0
    res = {'wall': wall, 'replay': base, 'replay_error': base / wall - 1, 'last_commit': lastc, 'last_commit_measured': commits[-1][1] - T0,
           'shares': {'text with positions of postings': TEXT_OF_POST, 'finalize terms': FIN, 'merge terms': MRG}, 'segments_without_own_blocks': sum(s['own'] != 1 for c in cycles for s in c['segs']), 'steps': []}
    for st in (1, 2, 3, 4, 5):
        row = {'steps': f'1 to {st}' if st > 1 else '1'}
        for nm, kw in (('perfect 8', dict(H=8)), ('6/2/4', dict(H=6, d_=2, p_=4)), ('no limit', dict(H=1000))):
            x, _ = run(step=st, **kw); row[nm] = base / x
        res['steps'].append(row)
    print(json.dumps(res, indent=1))
    if len(sys.argv) > 2: Path(sys.argv[2]).write_text(json.dumps(res, indent=1))
