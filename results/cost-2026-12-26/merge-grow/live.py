#!/usr/bin/env python3
"""Bytes written and CPU of a server under a steady small load, old against new. The same spans go to every side at the
same time; a server commits every 0.5 s (its default).
usage: live.py <work folder> <spans/s> <seconds> <name=magpie-server> <name=magpie-server> ...
TWICE=<seconds>: each span is written at its start and again so many seconds later (lib.py).
STORE=<store> starts from a copy of that store (links) and not from one of 20,000 spans.
About a minute: live.py /tmp/w 20 60 old=<binary> new=<binary>"""
import sys
from lib import *
work, rate, secs = sys.argv[1], float(sys.argv[2]), int(sys.argv[3])
S = sides(sys.argv[4:])
os.makedirs(work, exist_ok=True)
store = os.environ.get('STORE')
if not store:
    store = f'{work}/base'
    base(S[0][1], store)
P, port = [], 20000 + int(rate) * 10
for i, (name, binary) in enumerate(S):
    d = f'{work}/live-{name}-{int(rate)}'
    copy_store(store, d)
    P.append((name, d, Client(port + i), server(binary, d, port + i)))
time.sleep(3)
start, seen, load, sent, raw, t0 = {n: used(p.pid) for n, _, _, p in P}, {n: [] for n, *_ in P}, Load(rate), 0, 0, time.time()
first = machine_load()
while time.time() - t0 < secs:
    k = max(1, int(rate / 2))
    b = body(load.take(k))
    raw, sent = raw + len(b), sent + k
    for n, d, c, p in P:
        c.go('/v1/traces', b)
        seen[n].append(segments(d))
    time.sleep(max(0, t0 + sent / rate - time.time()))
time.sleep(2)
for n, d, c, p in P:
    a, g = [x - y for x, y in zip(used(p.pid), start[n])], seen[n]
    row = {'side': n, 'store_at_start': 'large' if os.environ.get('STORE') else '20,000 spans', 'spans_per_s': rate, 'each_span_twice_after_s': load.twice or None, 'seconds': round(time.time() - t0), 'spans': sent, 'request_mb': round(raw / 1e6, 1), 'written_mb': round(a[0]), 'to_disk_mb': round(a[1]), 'cpu_s': round(a[2], 1)}
    for i, x in enumerate(('spans', 'traces')):
        row[x + '_segments'] = {'avg': round(mean(s[i][0] for s in g), 1), 'max': max(s[i][0] for s in g)}
    row['old_spans_max'], row['old_summaries_max'] = max(s[0][2] for s in g), max(s[1][2] for s in g)
    row['store_mb'] = round(sum(os.path.getsize(os.path.join(r, f)) for r, _, fs in os.walk(d) for f in fs) / 1e6, 1)
    row['machine'] = f'before {first}, after {machine_load()}'
    print(json.dumps(row), flush=True)
    stop(p)
    shutil.rmtree(d)
