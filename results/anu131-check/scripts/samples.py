"""ANU-131: the CPU samples of a traced load (trace.sh), split by role, stage and kind of work; for all samples, and for
the samples that fall on the critical path (critical.py, path.tsv.gz). usage: samples.py <trace dir> <out.json>"""
import bisect, collections as co, gzip, json, re, sys
from pathlib import Path
d, out = Path(sys.argv[1]), Path(sys.argv[2])
sys.argv = [sys.argv[0]]
path, names = [], {}
for line in gzip.open(d / 'path.tsv.gz', 'rt') if (d / 'path.tsv.gz').exists() else ():   # none: a run with no scheduler events
    if line:
        tid, nm, a, b, kind = line.rstrip('\n').split('\t')
        path.append((int(a), int(b), int(tid), kind))
path.sort(); pstart = [p[0] for p in path]
role, ev, fstart, mfield = {}, co.defaultdict(list), co.defaultdict(list), co.defaultdict(list)
for line in open(d / 'stages.tsv'):
    f = line.rstrip('\n').split('\t')
    if f[0] == 'T': role[int(f[1])] = f[2]
    elif f[2] == 'fin.field_start': fstart[int(f[1])].append((int(f[3]), int(f[5])))
    elif f[2] == 'mg.field': mfield[int(f[1])].append((int(f[3]), int(f[4]), int(f[5])))
    if f[0] == 'E' and int(f[4]) > int(f[3]): ev[int(f[1])].append((int(f[3]), int(f[4]), f[2]))
T0, T1 = next((a, b) for e in ev.values() for a, b, n in e if n == 'm.load')
# innermost stage by time, per thread
cuts = {}
for t, e in ev.items():
    pts = sorted([(a, 1, b - a, i) for i, (a, b, _) in enumerate(e)] + [(b, 0, 0, i) for i, (a, b, _) in enumerate(e)], key=lambda p: (p[0], p[1], -p[2]))
    op, c = {}, []
    for at, k, ln, i in pts:
        if k: op[i] = ln
        else: op.pop(i, None)
        c.append((at, e[min(op, key=lambda i: (op[i], -e[i][0]))][2] if op else 'other'))
    cuts[t] = ([x[0] for x in c], [x[1] for x in c])
def stage(t, at):
    if t not in cuts: return 'other'
    i = bisect.bisect_right(cuts[t][0], at) - 1
    return cuts[t][1][i] if i >= 0 else 'other'
for x in (fstart, mfield):
    for v in x.values(): v.sort()
def field(t, at, stg):
    """the field whose terms are written at this moment (finalize: the last field started; merge: the field's event)"""
    if stg == 'mg.field':
        i = bisect.bisect_right(mfield[t], (at, 1 << 62, 0)) - 1
        return mfield[t][i][2] if i >= 0 else -1
    if stg == 'fin.inverted' and fstart[t]:
        i = bisect.bisect_right(fstart[t], (at, 1 << 62)) - 1
        return fstart[t][i][1] if i >= 0 else -1
    return -1
def part(st):
    s = ' '.join(st)
    if 'PackWriter' in s: return 'pack blocks (CRC, zstd 1)' if 'seal' in s else 'pack other'
    if 'TermDictionaryBuilder' in s or 'tantivy_fst' in s or 'TermInfoStoreWriter' in s: return 'dictionary'
    if 'TfAndPositionRecorder' in s: return 'text with positions'
    if 'ZSTD_' in s or 'zstd' in s: return 'zstd'
    return 'rest'
def leaf(st):
    s = st[0] if st else ''
    j = ' '.join(st[:12])
    if re.search(r'page_fault|do_mem_abort|el0_da|clear_page|__alloc_pages|handle_mm', j): return 'page faults'
    if re.search(r'malloc|_int_free|cfree|^free|realloc|calloc|unlink_chunk|arena|tcache|munmap|madvise|brk|sysmalloc|systrim', j.split(' ', 3)[0] + ' ' + s): return 'allocator'
    if re.search(r'memcpy|memmove|memset', s): return 'memory copy'
    return 'other'
HEAD = re.compile(r'^\s*(.+?)\s+(\d+)\s+(\d+)\.(\d+):')
by_field = co.Counter()
tot, crit, leaves, cleaf, syms = co.Counter(), co.Counter(), co.Counter(), co.Counter(), co.defaultdict(co.Counter)
n = 0
def flush(h, st):
    global n
    tid, at = int(h[2]), int(h[3]) * 10**9 + int(h[4])
    if not T0 <= at <= T1: return
    n += 1
    i = bisect.bisect_right(pstart, at) - 1
    on = i >= 0 and path[i][2] == tid and path[i][1] >= at
    k = (role.get(tid, '?'), stage(tid, at), part(st))
    l = leaf(st)
    fl = field(tid, at, k[1])
    if fl >= 0: by_field[(k[0], k[1], fl, k[2])] += 1
    tot[k] += 1; leaves[(k[0], l)] += 1
    syms[(k[0], k[1])][st[0] if st else '?'] += 1
    if on: crit[k] += 1; cleaf[l] += 1
h, st = None, []
with gzip.open(d / 'cpu.txt.gz', 'rt', errors='replace') as f:
    for line in f:
        if not line.strip():
            if h: flush(h, st)
            h, st = None, []
        elif line[0] in '\t ' and h is not None and re.match(r'^\s+[0-9a-f]+ ', line):
            st.append(line.strip().split(' ', 1)[1])
        else:
            h, st = HEAD.match(line), []
if h: flush(h, st)
json.dump({'samples': n, 'on_path': sum(crit.values()),
  'all': [[*k, v] for k, v in tot.most_common()], 'critical': [[*k, v] for k, v in crit.most_common()],
  'by_field': [[*k, v] for k, v in by_field.most_common()],
  'leaf_all': [[*k, v] for k, v in leaves.most_common()], 'leaf_critical': dict(cleaf.most_common()),
  'top_symbols': {' '.join(k): c.most_common(12) for k, c in syms.items() if sum(c.values()) > n * 0.01}}, open(out, 'w'), indent=1)
print(f'{n} samples, {sum(crit.values())} on the path')
c = co.Counter()
for (r, s, p), v in crit.items(): c[(r, s, p)] += v
for k, v in c.most_common(24): print(f'{100 * v / max(1, sum(crit.values())):5.1f}% of the path samples  {k}')
print('leaf', {k: round(100 * v / n, 1) for k, v in co.Counter({l: sum(v for (r, x), v in leaves.items() if x == l) for l in {x for _, x in leaves}}).items()})
