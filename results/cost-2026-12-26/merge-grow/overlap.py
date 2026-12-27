#!/usr/bin/env python3
"""How many segments cover one moment while small commits come in? (`magpie-scale segments`, which opens the store
read-only next to the server, every 10 s; its depth is the mean over 1,000 moments of the time range of the store.)
OLD_TRACE=1: one trace of the load started long ago (a trace of the first store).
usage: overlap.py <work folder> <spans/s> <seconds> <magpie-scale> <name=magpie-server> ..."""
import sys
from lib import *
work, rate, secs, scale = sys.argv[1], float(sys.argv[2]), int(sys.argv[3]), sys.argv[4]
S = sides(sys.argv[5:])
base(S[0][1], f'{work}/base')
P = []
for i, (n, binary) in enumerate(S):
    d = f'{work}/overlap-{n}'
    copy_store(f'{work}/base', d)
    P.append((n, d, Client(26000 + i), server(binary, d, 26000 + i)))


def find(x, k):
    return x[k] if k in x else next((y for v in x.values() if isinstance(v, dict) for y in [find(v, k)] if y), None)


seen, load, sent, looks, t0 = {n: [] for n, *_ in P}, Load(rate), 0, 0, time.time()
while time.time() - t0 < secs:
    k = max(1, int(rate / 2))
    b = body(load.take(k))
    sent += k
    for n, d, c, p in P:
        c.go('/v1/traces', b)
    if time.time() - t0 > 10 * (looks + 1):
        looks += 1
        for n, d, c, p in P:
            subprocess.run([scale, 'segments', '--store', d, '--out', d + '.json'], check=True, stdout=subprocess.DEVNULL)
            seen[n].append(json.load(open(d + '.json')))
            os.remove(d + '.json')
    time.sleep(max(0, t0 + sent / rate - time.time()))
for n, d, c, p in P:
    stop(p)
    shutil.rmtree(d)
    for i in ('spans', 'traces'):
        v = [find(r, i) for r in seen[n]]
        print(json.dumps({'side': n, 'goes_on_with_an_old_trace': bool(os.environ.get('OLD_TRACE')), 'index': i, 'spans_per_s': rate, 'seconds': secs, 'looks': looks, 'segments_avg': round(mean(x['segments'] for x in v), 1), 'cover_one_moment_mean': round(mean(x['depth_mean'] for x in v), 2), 'cover_one_moment_worst_look': round(max(x['depth_mean'] for x in v), 2), 'cover_one_moment_max': max(x['depth_max'] for x in v)}))
