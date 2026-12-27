#!/usr/bin/env python3
"""Makes the large store of queries.py: N made-up spans over 30 days in traces of 10, by `magpie-server import`, then 15,000
spans of now over HTTP, 500 in a request (so that a growing segment is at the newest end).
usage: big.py <magpie-server> <new store> <N>"""
import sys
from multiprocessing import Pool
import lib
from lib import *
binary, d, N = sys.argv[1], sys.argv[2], int(sys.argv[3])
weights = [0.0]
for i in range(len(WORDS)):
    weights.append(((i + 1) / len(WORDS)) ** (1 / 3))
weights = weights[1:]
end = int(time.time() * 1000) - 3600000
step = 30 * 86400000 / N


def part(k):
    r, out = random.Random(k), []
    say = lambda: ' '.join(r.choices(WORDS, cum_weights=weights, k=70)) + (' zqcommon' if r.random() < 0.025 else '')
    for t in range(k * 1000, (k + 1) * 1000):
        trace, at = f'{r.getrandbits(128):032x}', end - int((N - t * 10) * step)
        ids = [f'{r.getrandbits(64):016x}' for _ in range(10)]
        for j in range(10):
            s = {'traceId': trace, 'spanId': ids[j], 'name': 'chat', 'kind': 'model_generation', 'model': r.choice(['m1', 'm2', 'm3']), 'userId': f'user_{(t * 7919) % 501}', 'sessionId': f's{t // 10}',
                 'startedAt': at + j * 100, 'endedAt': at + j * 100 + 900, 'status': 'error' if r.random() < 0.02 else 'ok', 'inputTokens': r.randint(10, 9999), 'input': say(), 'output': say()}
            if j:
                s['parentSpanId'] = ids[0]
            out.append(json.dumps(s))
    return ('\n'.join(out) + '\n').encode()


if __name__ == '__main__':
    p = subprocess.Popen([binary, 'import', '--dir', d, '--format', 'magpie', '--memory-mb', '512', '-'], stdin=subprocess.PIPE)
    with Pool(2) as pool:
        for x in pool.imap(part, range(N // 10000), chunksize=4):
            p.stdin.write(x)
    p.stdin.close()
    assert p.wait() == 0
    s = server(binary, d, 18900)
    c, load = Client(18900), Load(200)
    for _ in range(30):
        c.go('/v1/traces', body(load.take(500)))
        time.sleep(.6)
    time.sleep(3)
    stop(s)
    print(segments(d), 'bytes', sum(os.path.getsize(os.path.join(r, f)) for r, _, fs in os.walk(d) for f in fs))
