#!/usr/bin/env python3
"""Query times on a large store while spans come in, one side at a time, so that no side pays for the merges of the other.
Give the sides in one order, then in the other order.
usage: queries.py <store, not changed> <work folder on the same disk> <spans/s> <seconds> <name=magpie-server> ..."""
import sys, threading
from lib import *
store, work, rate, secs = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
S = sides(sys.argv[5:])
H = 3600000
now = int(time.time() * 1000)
post = lambda path, b: lambda c: c.go(path, b)


def pages(c):
    cur = None
    for _ in range(20):
        cur = json.loads(c.go('/v1/traces/find', {'limit': 50, **({'cursor': cur} if cur else {})}))['nextCursor']


T = {'text': {'words': 'zqcommon'}}
Q = {
    'list of traces': post('/v1/traces/find', {'limit': 50, 'previewChars': 200}),
    'list of errors': post('/v1/traces/find', {'filter': {'hasError': True}, 'limit': 50}),
    'list of a user': post('/v1/traces/find', {'filter': {'userId': 'user_7'}, 'limit': 50}),
    '20 pages': pages,
    'newest spans': post('/v1/search', {'limit': 50}),
    'word': post('/v1/search', {'filter': T, 'limit': 50}),
    'phrase': post('/v1/search', {'filter': {'text': {'phrase': f'{WORDS[1]} {WORDS[0]}'}}, 'limit': 50}),
    'contains': post('/v1/search', {'filter': {'text': {'contains': 'qcomm'}}, 'limit': 50}),
    'contains, count': post('/v1/count', {'filter': {'text': {'contains': 'qcomm'}}}),
    'word, count': post('/v1/count', {'filter': T}),
    'sum by model, 1 h': post('/v1/aggregate', {'groupBy': {'field': 'model'}, 'from': now - H, 'to': now + 9 * H}),
    'sum by model, all': post('/v1/aggregate', {'groupBy': {'field': 'model'}}),
    'trace stats, all': post('/v1/traces/stats', {}),
    'sessions': post('/v1/sessions/find', {'limit': 50}),
}
for i, (name, binary) in enumerate(S):
    d = f'{work}/q-{name}'
    copy_store(store, d)
    port = 23000 + i
    p = server(binary, d, port)
    c, end, seen = Client(port), [False], []

    def feed():
        load, w, sent, t0 = Load(rate), Client(port), 0, time.time()
        while not end[0]:
            k = max(1, int(rate / 2))
            w.go('/v1/traces', body(load.take(k)))
            sent += k
            seen.append(segments(d))
            time.sleep(max(0, t0 + sent / rate - time.time()))

    th = threading.Thread(target=feed)
    th.start()
    time.sleep(3)
    for q in Q.values():
        q(c)
    first, a0, t0, times, order = machine_load(), used(p.pid), time.time(), {q: [] for q in Q}, random.Random(3)
    while time.time() - t0 < secs:
        names = list(Q)
        order.shuffle(names)
        for q in names:
            t = time.perf_counter()
            Q[q](c)
            times[q].append((time.perf_counter() - t) * 1000)
        time.sleep(.05)
    a = [x - y for x, y in zip(used(p.pid), a0)]
    end[0] = True
    th.join()
    print(json.dumps({'side': name, 'place_in_order': i + 1, 'spans_per_s': rate, 'seconds': secs, 'rounds': len(times['word']), 'spans': seen[-1][0][1], 'traces': seen[-1][1][1], 'span_segments': {'avg': round(mean(s[0][0] for s in seen), 1), 'max': max(s[0][0] for s in seen)},
                      'traces_segments': {'avg': round(mean(s[1][0] for s in seen), 1), 'max': max(s[1][0] for s in seen)}, 'to_disk_mb': round(a[1]), 'cpu_s': round(a[2], 1), 'machine': f'before {first}, after {machine_load()}',
                      'ms_p50_p95': {q: [round(pct(v, .5), 2), round(pct(v, .95), 2)] for q, v in times.items()}}), flush=True)
    stop(p)
    shutil.rmtree(d)
