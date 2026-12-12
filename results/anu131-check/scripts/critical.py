"""ANU-131: where the wall clock of one traced load goes (trace.sh), on-CPU and off-CPU, and the critical path traced
back from the end of close. usage: critical.py <trace dir> <out.json>

Threads: every thread of the load, its role from the probe (main, writer, idxS / idxT: the indexer of the span / the
traces index, zcmp: a doc store compressor, mrgS / mrgT: merge threads, updS / updT: the segment updaters).
Walk: start at the main thread at the end of close. While the thread at hand runs, or is ready and waits for a CPU, the
wall clock belongs to it. Where it was blocked, go to the thread that woke it, at the moment of the wake. A wait under
0.2 ms stays with the thread. Blocked on the disk (state D), or woken by no thread of the load: the wall clock belongs to that wait. So every moment from open to the
end of close belongs to exactly one thread. The stage of a moment is the innermost stage of the probe around it."""
import bisect, collections as co, gzip, json, os, re, sys
from pathlib import Path

d, out = Path(sys.argv[1]), Path(sys.argv[2])
role, ev = {}, co.defaultdict(list)
for line in open(d / 'stages.tsv'):
    f = line.rstrip('\n').split('\t')
    if f[0] == 'T':
        role[int(f[1])] = f[2]
    else:
        ev[int(f[1])].append((int(f[3]), int(f[4]), f[2], int(f[5]), int(f[6])))
main = next(t for t, r in role.items() if r == 'main')
T0, T1 = next((a, b) for a, b, n, *_ in ev[main] if n == 'm.load')

LINE = re.compile(r'^\s*(.+?)\s+(-?\d+)\s+\[(\d+)\]\s+(\d+)\.(\d+):\s+sched:(\w+):\s+(.*)$')
SW = re.compile(r'prev_pid=(\d+) prev_prio=-?\d+ prev_state=(\S+) ==> next_comm=.* next_pid=(\d+) ')
PID = re.compile(r' pid=(\d+) ')
own, parent, tl, n = {main}, {}, co.defaultdict(list), 0
with gzip.open(d / 'sched.txt.gz', 'rt', errors='replace') as f:
    for line in f:
        m = LINE.match(line)
        if not m:
            continue
        n += 1
        tid, t, e, rest = int(m[2]), int(m[4]) * 10**9 + int(m[5]), m[6], m[7]
        if e == 'sched_switch':
            s = SW.search(rest + ' ')
            p, st, q = int(s[1]), s[2], int(s[3])
            if p in own:
                tl[p].append((t, 'out', st))
            if q in own:
                tl[q].append((t, 'in', None))
        else:
            p = int(PID.search(rest + ' ')[1])
            if e == 'sched_wakeup_new' and tid in own:
                own.add(p); parent[p] = tid
            if p in own:
                tl[p].append((t, 'wake', tid))
def name(t):
    r = role.get(t, '?')
    return 'zcmp<' + name(parent[t]) if r == 'zcmp' and t in parent else r

# Intervals of each thread: (start, end, 'run' | 'ready' | 'blocked' | 'disk', waker)
iv = {}
for t, es in tl.items():
    es.sort(key=lambda x: x[0])
    L, state, since, waker, early = [], 'run' if t == main else 'new', T0 if t == main else es[0][0], None, None
    for at, k, x in es:
        if k == 'wake':
            if state in ('blocked', 'disk'):
                L.append((since, at, state, x)); state, since = 'ready', at
            elif state == 'new':
                state, since, waker = 'ready', at, x
                L.append((at - 1, at, 'blocked', x))
            else:
                early = (at, x)
        elif k == 'out':
            if state != 'run':
                continue
            L.append((since, at, 'run', None)); since = at
            if x.startswith('R'):
                state = 'ready'
            elif early and at - early[0] < 50_000:   # woken while it went to sleep: it is ready at once
                state = 'ready'; L.append((at, at, 'blocked', early[1]))
            else:
                state = 'disk' if x.startswith('D') else 'blocked'
            early = None
        else:
            if state in ('blocked', 'disk'):
                L.append((since, at, state, None))
            elif state == 'ready':
                L.append((since, at, 'ready', None))
            state, since = 'run', at
    L.append((since, max(since, T1), state, None))
    iv[t] = L

# Stage of each moment of a thread: the innermost probe event.
def flat(events):
    """cuts (start, name, a) of the innermost stage over time"""
    pts = []
    for i, (a, b, nm, x, y) in enumerate(events):
        if b > a:
            pts.append((a, 1, b - a, i)); pts.append((b, 0, 0, i))
    pts.sort(key=lambda p: (p[0], p[1], -p[2]))
    cuts, open_ = [], {}
    for at, k, _, i in pts:
        if k: open_[i] = events[i][1] - events[i][0]
        else: open_.pop(i, None)
        j = min(open_, key=lambda i: (open_[i], -events[i][0])) if open_ else None
        cuts.append((at, events[j][2] if j is not None else 'other', j))
    return cuts
cuts = {t: flat(e) for t, e in ev.items()}
def stages(t, a, b):
    """(stage, start, end, event index) over [a, b) of thread t"""
    c = cuts.get(t)
    if not c:
        yield ('other', a, b, None); return
    i = bisect.bisect_right(c, (a, '￿', 1 << 60)) - 1
    at = a
    while at < b:
        nm, j = (c[i][1], c[i][2]) if i >= 0 else ('other', None)
        end = min(b, c[i + 1][0]) if i + 1 < len(c) else b
        if end > at:
            yield (nm, at, end, j)
        at = max(at, end); i += 1

# The walk. A wait under SHORT is a lock that two threads wanted at one moment (the allocator: the indexer frees what
# the caller allocated), not work that had to come first: it stays with the thread that waited.
SHORT = int(os.environ.get("SHORT_NS", 200_000))
path, cur, t = [], main, T1
starts = {k: [x[0] for x in v] for k, v in iv.items()}
guard = 0
while t > T0 and guard < 20_000_000:
    guard += 1
    L = iv[cur]
    i = bisect.bisect_left(starts[cur], t) - 1
    while i >= 0 and L[i][2] == 'blocked' and L[i][1] > t:
        i -= 1
    if i < 0:
        path.append((cur, T0, t, 'before the thread')); break
    a, b, kind, waker = L[i]
    a = max(a, T0)
    if kind == 'blocked' and waker in iv and waker != cur and b <= t and (b - a >= SHORT or b - a == 1):   # 1 ns: the thread was made here
        if b < t:
            path.append((cur, b, t, 'gap'))
        cur, t = waker, b
        # the waker runs at that moment
        continue
    path.append((cur, a, t, kind)); t = a
path.reverse()

crit, crit_kind, by_role = co.Counter(), co.Counter(), co.Counter()
seg_split = co.Counter()
for tid, a, b, kind in path:
    by_role[name(tid)] += b - a
    for nm, x, y, j in stages(tid, a, b):
        crit[(name(tid), nm, kind)] += y - x
        if nm == 'ix.docs':
            seg_split[(tid, j)] += y - x
        if nm == 'mg.field':
            crit_kind[('mg.field', name(tid), ev[tid][j][3])] += y - x

# The documents part of a segment: insert postings, columns, doc store (without its waits), by the sums of the probe.
docs_split = co.Counter()
for (tid, j), ns in seg_split.items():
    e = ev[tid]
    a, b = e[j][0], e[j][1]
    acc = {nm: v for at, _, nm, v, _ in e if nm.startswith('acc.') and at >= b}  # the first after b: dict keeps the last
    acc = {}
    for at, _, nm, v, _ in e:
        if nm.startswith('acc.') and b <= at < b + 10**9 and nm not in acc:
            acc[nm] = v
    wait = sum(y - x for x, y, nm, *_ in e if nm == 'st.send_wait' and x >= a and y <= b)
    idle = sum(y - x for x, y, nm, *_ in e if nm == 'ix.wait' and x >= a and y <= b)
    parts = {'postings': acc.get('acc.postings', 0), 'columns': acc.get('acc.fast', 0), 'store rows': max(0, acc.get('acc.store', 0) - wait)}
    parts['rest'] = max(0, (b - a) - idle - wait - sum(parts.values()))
    tot = sum(parts.values()) or 1
    for k, v in parts.items():
        docs_split[(name(tid), k)] += ns * v / tot

# Every thread: on-CPU, ready, blocked, disk over the load, by role; and by stage (all work, not only the critical one).
threads, work = co.defaultdict(co.Counter), co.Counter()
for tid, L in iv.items():
    for a, b, kind, _ in L:
        a, b = max(a, T0), min(b, T1)
        if b > a:
            threads[name(tid)][kind] += b - a
            if kind == 'run':
                for nm, x, y, j in stages(tid, a, b):
                    work[(name(tid), nm)] += y - x
alldocs = co.Counter()
for tid, e in ev.items():
    for at, _, nm, v, _ in e:
        if nm.startswith('acc.'):
            alldocs[(name(tid), nm)] += v
    for x, y, nm, *_ in e:
        if nm in ('st.send_wait',):
            alldocs[(name(tid), nm)] += y - x

S = 1e9
wall = (T1 - T0) / S
main_ev = co.Counter()
for a, b, nm, *_ in ev[main]:
    main_ev[nm] += (b - a) / S
json.dump({
    'wall': wall, 'sched_events': n, 'critical_sum': sum(crit.values()) / S,
    'critical_by_role': {k: v / S for k, v in by_role.most_common()},
    'critical': [[*k, v / S] for k, v in crit.most_common()],
    'critical_docs': [[*k, v / S] for k, v in docs_split.most_common()],
    'critical_merge_fields': [[*k, v / S] for k, v in crit_kind.most_common()],
    'threads': {r: {k: v / S for k, v in c.items()} for r, c in threads.items()},
    'cpu_seconds': sum(c['run'] for c in threads.values()) / S,
    'work': [[*k, v / S] for k, v in work.most_common()],
    'docs_all': [[*k, v / S] for k, v in alldocs.most_common()],
    'main': dict(main_ev),
}, open(out, 'w'), indent=1)
# the path itself for the next script (samples on the path, the replay)
with gzip.open(d / 'path.tsv.gz', 'wt') as f:
    for tid, a, b, kind in path:
        f.write(f'{tid}\t{name(tid)}\t{a}\t{b}\t{kind}\n')
print(f'wall {wall:.2f} s, on the path {sum(crit.values()) / S:.2f} s, cpu {sum(c["run"] for c in threads.values()) / S:.1f} s, {n} scheduler events, {len(path)} pieces')
for k, v in crit.most_common(28):
    print(f'{v / S:8.2f} s {100 * v / S / wall:5.1f}%  {k}')
print({f'{a} {b}': round(v / S, 2) for (a, b), v in docs_split.most_common()})
