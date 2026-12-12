"""ANU-131: prints every number of the section in docs/FINDINGS.md from the raw files of results/anu131-check/.
usage: python3 tables.py [<folder of the raw files>]"""
import collections as co, json, statistics as st, sys
from pathlib import Path
d = Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parent.parent
runs = [json.loads(l) for l in open(d / 'runs.jsonl')]
SETS = ['small', 'real-wildchat', 'heavy']
F105 = {'small': 46.335, 'real-wildchat': 40.132, 'heavy': 158.732}   # docs/FINDINGS.md F105
sel = lambda **k: [r for r in runs if all(r[a] == b for a, b in k.items())]
fmt = lambda xs: ' / '.join(f'{x:.2f}' for x in xs)
import re
# a label of a repeated run ends with -1, -2, ...
group = co.defaultdict(list)
for r in runs: group[re.sub(r'-\d+$', '', r['label'])].append(r)

bad = [r['label'] for r in runs if r['rc'] != 0 or r['q_ok'] != 8]
print(f'{len(runs)} loads; with a failed step or a wrong answer: {bad or "none"}\n')

print('## 1. The base: open through close, seconds, no profiler')
base = {}
for s in SETS:
    b, f, w = ([r['seconds'] for r in group.get(f'{x}-{s}-{y}', [])] for x, y in (('base', 'none'), ('f105', 'none'), ('base', 'disk')))
    base[s] = st.median(b)
    g = group[f'base-{s}-none']
    print(f'{s:14} main {fmt(b)} (median {base[s]:.2f}); F105 commit {fmt(f)}; F105 table {F105[s]} ({base[s] / F105[s] - 1:+.1%}); WAL on {fmt(w)} ({st.median(w) / base[s] - 1:+.1%});'
          f' CPU {st.median(r["user_s"] + r["sys_s"] for r in g) / base[s]:.2f} cores; segments {g[0]["segments"]}, L {g[0]["L"]}, peak RSS {max(r["peak_rss_bytes"] for r in g) / 1e9:.2f} GB')

def cat(role, stage, kind):
    if kind == 'disk': return 'waits for the disk'
    if kind == 'blocked' : return 'short waits'
    if role.endswith('T') or 'T' in role.split('<')[-1][-1:]: return 'traces index, all'
    if role in ('main', 'reader'): return {'m.read': 'caller: read the JSON', 'c.prepare': 'caller: prepare', 'c.record': 'caller: prepare'}.get(stage, 'caller: other, close')
    if role == 'writer': return 'writer: apply' if stage in ('w.apply', 'w.trace_nums', 'w.send_wait', 'w.idle') else 'writer: commit'
    if role == 'idxS': return 'indexer: documents' if stage.startswith('ix.') else 'finalize: terms' if stage in ('fin.inverted', 'fin.sort_terms') else 'finalize: columns, store'
    if role == 'mrgS': return 'merge: terms' if stage in ('mg.field', 'mg.inverted') else 'merge: columns, store'
    if role.startswith('zcmp'): return 'store compressor'
    return 'updater'

print('\n## 2. The recorders: what they cost')
for s in SETS + ['small-disk']:
    k = f'{s}-none' if s in SETS else s
    b = base[s] if s in SETS else st.median(r['seconds'] for r in group['base-small-disk'])
    x = [(n, group[n][0]['seconds']) for n in (f'probe-{k}', f'{k}-cpu', f'{k}-sched') if n in group]
    print(f'{k:20}', '; '.join(f'{n} {v:.2f} s ({v / b - 1:+.1%})' for n, v in x))

print('\n## 3. The critical path, seconds and percent of the wall clock')
P = {}
for k in ['small-none', 'real-wildchat-none', 'heavy-none', 'small-disk'] + sorted(p.name[9:-11] for p in d.glob('critical-win-*-sched.json')):
    f = d / f'critical-{k}-sched.json'
    if not f.exists(): continue
    c = json.loads(f.read_text()); t = co.Counter()
    for role, stage, kind, v in c['critical']: t[cat(role, stage, kind)] += v
    x = {a: v for r, a, v in c['critical_docs'] if r == 'idxS'}; docs = t.pop('indexer: documents', 0); tot = sum(x.values()) or 1
    t['indexer: text to postings'] = docs * x.get('postings', 0) / tot
    t['indexer: columns, rows, rest'] = docs - t['indexer: text to postings']
    P[k] = (c, t)
names = sorted({n for _, t in P.values() for n in t}, key=lambda n: -sum(t[n] for _, t in P.values()))
print(f'{"":32}' + ''.join(f'{k:>24}' for k in P))
for n in names: print(f'{n:32}' + ''.join(f'{t[n]:13.2f} s {100 * t[n] / c["wall"]:6.1f}%' for c, t in P.values()))
print(f'{"wall clock":32}' + ''.join(f'{c["wall"]:13.2f} s       ' for c, t in P.values()))
print(f'{"on-CPU, all threads":32}' + ''.join(f'{c["cpu_seconds"]:13.2f} s       ' for c, t in P.values()))

print('\n## 4. Each thread: seconds on the CPU, ready, blocked, on the disk')
for k, (c, _) in P.items():
    print(k)
    for r, v in sorted(c['threads'].items(), key=lambda x: -x[1].get('run', 0)):
        if v.get('run', 0) >= 0.05: print(f'   {r:12}' + ''.join(f'{a} {v.get(a, 0):8.2f}  ' for a in ('run', 'ready', 'blocked', 'disk')))

print('\n## 5. The best possible speedup (the replay, replay.py)')
for k in P:
    f = d / f'replay-{k}-sched.json'
    if not f.exists(): continue
    r = json.loads(f.read_text()); c, t = P[k]; sh = r['shares']
    print(f'{k}: measured {r["wall"]:.2f} s, replayed {r["replay"]:.2f} s ({r["replay_error"]:+.1%}); text with positions {sh["text with positions of postings"]:.0%} of the postings work;'
          f' finalize terms D/P/R {sh["finalize terms"]["D"]:.0%}/{sh["finalize terms"]["P"]:.0%}/{sh["finalize terms"]["R"]:.0%}, largest field {sh["finalize terms"]["Dmax"]:.0%} of D; merge {sh["merge terms"]["D"]:.0%}/{sh["merge terms"]["P"]:.0%}/{sh["merge terms"]["R"]:.0%}, largest {sh["merge terms"]["Dmax"]:.0%}')
    for s in r['steps']: print('   steps', f'{s["steps"]:8}', '  '.join(f'{a}: {v:.2f}x' for a, v in s.items() if a != 'steps'))
    # the plain bound on the measured path: the part that a step splits goes 8 times faster, all else stays
    W = c['wall']; text = t['indexer: text to postings'] * sh['text with positions of postings']
    ft, mt = t['finalize: terms'], t['merge: terms']; F, M = sh['finalize terms'], sh['merge terms']
    left = lambda x, q, p4: max(x * (q['R'] / 8 + q['P'] / (8 if p4 else 1)), x * q['D'] * q['Dmax'])
    saved = {1: text * 7 / 8}
    saved[2] = saved[1] + ft - left(ft, F, False) + mt - left(mt, M, False)
    saved[3] = saved[2] + t['store compressor'] * 7 / 8
    saved[4] = saved[3] + left(ft, F, False) - left(ft, F, True) + left(mt, M, False) - left(mt, M, True)
    split = text + ft + mt + t['store compressor']
    print(f'   on the path: {split / W:.0%} can be split by steps 1 to 4, {1 - split / W:.0%} stays; the plain bound of steps 1, 1-2, 1-3, 1-4: ' + ', '.join(f'{W / (W - x):.2f}x' for x in saved.values()))

print('\n## 6. The cheap wins (no change of Tantivy). Speedup: against main of the same list where it ran there (final-*), else the base of part 1')
def ref(g):
    s, d_ = g[0]['set'], g[0]['durability']
    for k in ((f'final-{s}-{d_}', f'base-{s}-{d_}') if g[0]['label'].startswith('win-') else (f'base-{s}-{d_}',)):
        if k in group: return group[k]
    return group[f'base-{s}-none']
def line(name, g):
    b = ref(g); m, n = (st.median(r['seconds'] for r in x) for x in (g, b))
    size = '  '.join(f'{x} {st.median(r[x] for r in g) / st.median(r[x] for r in b) - 1:+.2%}' for x in 'WAL')
    anon = f' (anonymous {g[0]["peak_anon_bytes"] / 1e9:.2f})' if g[0].get('peak_anon_bytes') else ''
    print(f'{name:34} {fmt([r["seconds"] for r in g]):24} {n / m:5.2f}x  {size}  segments {"/".join(sorted({str(r["segments"]) for r in g}))}  commits {g[0]["commits"]:2}'
          f'  RSS {max(r["peak_rss_bytes"] for r in g) / 1e9:.2f} GB{anon}  CPU {st.median(r["user_s"] + r["sys_s"] for r in g):5.1f} s  {g[0]["knobs"].replace("/usr/lib64/", "")}')
LISTS = [('the first look', ('scan-', 'second-', 'third-')), ('the memory of it, on heavy', ('lean-',)), ('a commit every 1 GiB; and the loader of today with one commit', ('more-',)),
         ('the final rounds', ('final-', 'win-')), ('the merges at the end: with them, and with none (final: TRY_FINAL_MB)', ('merge-',)), ('as upserts', ('upsert-',))]
for title, pre in LISTS:
    print(f'\n### {title}')
    for name, g in sorted(group.items(), key=lambda x: (x[1][0]['set'] if pre[0] == 'final-' else '', x[1][0]['durability'] if pre[0] == 'final-' else '')):
        if name.startswith(pre) and not name.endswith(('-cpu', '-sched')): line(name, g)
print('\n## 7. The queries: p50 in ms (median of the rounds; 8 runs of each query in a round)')
for s in SETS:
    for name, g in group.items():
        g = [r for r in g if r.get('q_p50_ms')]
        if g and g[0]['set'] == s and g[0]['durability'] == 'none':
            print(f'{name:34} segments {g[0]["segments"]:2}  ' + '  '.join(f'{q} {st.median(r["q_p50_ms"][q] for r in g):7.3f}' for q in g[0]['q_p50_ms']))
print('\n## 8. The same machine: the F105 harness, the rivals, the digest of every span')
for f in ('harness.txt', 'rivals.jsonl', 'digest.jsonl'):
    if (d / f).exists(): print((d / f).read_text().strip())
