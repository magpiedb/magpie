#!/usr/bin/env python3
"""bench.py <store> <old server> <new server> [part of a query name]...: times POST /v1/traces/stats of two builds on one
finished store of gen.py: old, new, new, old, each in a process of its own, with nothing else running. Prints for each
query the median ms of the warm calls of each run, the first call, and the most memory (MB) over the idle process.
Fails when an answer differs or a store file changes. bench.py --make <new server> <kind> <store>: makes a store."""
import http.client, json, os, statistics, subprocess, sys, tempfile, time

NOW, H = 1798284000000, 3600_000
span = lambda **c: {'anySpan': [c]}
QUERIES = {
    '*efun*': span(text={'contains': 'efun'}), 'phrase': span(text={'phrase': 'refund order'}), 'word': span(text={'words': 'refund'}),
    'model': span(model='gpt-4o'), 'user of a span': span(userId='u7'), 'score': {'anyScore': [{'name': 'quality', 'max': .2}]},
    'user': {'userId': 'u7'}, 'errors': {'hasError': True}, 'no condition': {},
}

def make(server, kind, store):
    with tempfile.TemporaryDirectory(dir=os.path.dirname(os.path.abspath(store))) as d:
        ps = [subprocess.Popen([sys.executable, os.path.join(os.path.dirname(os.path.abspath(__file__)), 'gen.py'), kind, d + '/x', str(p), '4']) for p in range(4)]
        assert all(p.wait() == 0 for p in ps)
        files = [f'{d}/x.{p}.{what}' for what in ('spans', 'scores') for p in range(4)]
        subprocess.run([server, 'import', '--dir', store, '--format', 'magpie', *files], check=True, stderr=subprocess.DEVNULL)

def files(store):
    return sorted((os.path.join(r, f), os.path.getsize(os.path.join(r, f))) for r, _, fs in os.walk(store) for f in fs if f.endswith(('.idx', '.fast', '.term', '.store', '.pos')))

def run(server, store, queries):
    p = subprocess.Popen([server, '--dir', store, '--http-addr', '127.0.0.1:4900', '--grpc-addr', '127.0.0.1:4901'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        for _ in range(400):
            try:
                c = http.client.HTTPConnection('127.0.0.1', 4900); c.request('GET', '/healthz'); c.getresponse().read(); break
            except OSError:
                time.sleep(.05)
        time.sleep(2)
        mem = lambda k: next(int(l.split()[1]) for l in open(f'/proc/{p.pid}/status') if l.startswith(k)) / 1024
        out = {}
        for name, body in queries.items():
            open(f'/proc/{p.pid}/clear_refs', 'w').write('5')
            before, ms = mem('VmRSS'), []
            while len(ms) < 2 or len(ms) < 21 and sum(ms) < 3000:
                t = time.perf_counter()
                c.request('POST', '/v1/traces/stats', json.dumps(body), {'content-type': 'application/json'})
                r = c.getresponse(); text = r.read()
                ms.append((time.perf_counter() - t) * 1e3)
                assert r.status == 200, text[:200]
            out[name] = (statistics.median(ms[1:]), ms[0], mem('VmHWM') - before, json.loads(text))
        return out
    finally:
        p.terminate(); p.wait()

def main():
    if sys.argv[1] == '--make':
        return make(*sys.argv[2:5])
    store, old, new, *only = sys.argv[1:]
    queries = {}
    for hours in (None, 24):
        for name, f in QUERIES.items():
            body = {'query': {'filter': {**f, **({'from': NOW - hours * H, 'to': NOW + H} if hours else {})}}, 'bars': 49}
            queries[f'{name}, {"24 h" if hours else "any time"}'] = body
    queries = {k: v for k, v in queries.items() if not only or any(o in k for o in only)}
    load, was = os.getloadavg()[0], files(store)
    runs = [(b, run(b, store, queries)) for b in (old, new, new, old)]
    assert files(store) == was, 'the store changed: run again'
    print(f'{os.path.basename(store)}, load before the run {load:.2f}, {os.cpu_count()} CPUs. ms: median warm call of run 1 / run 2 (first call); MB: most over idle')
    for name in queries:
        cells = []
        for b in (old, new):
            r = [x[name] for who, x in runs if who == b]
            cells.append(f'{r[0][0]:9.1f} /{r[1][0]:8.1f} ({r[0][1]:7.0f}) {max(x[2] for x in r):4.0f} MB')
        answers = [x[name][3] for _, x in runs]
        assert all(a == answers[0] for a in answers), f'{name}: the answers differ'
        print(f'{name:26} old {cells[0]}   new {cells[1]}   {answers[0]["scanned"]} traces, complete {str(answers[0]["complete"]).lower()}')

main()
