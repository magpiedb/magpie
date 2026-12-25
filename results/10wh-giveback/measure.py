#!/usr/bin/env python3
"""F193. Linux with glibc. Usage: measure.py <magpie-server> rest [MB more in the store] | trim [rounds] [MB] | steady | idle | time

rest    RssAnon, RSS and VmHWM 15 s after bursts of big answers, an export and big bodies
trim    a client that asks small requests back to back from the moment a trim begins
steady  one small request each 5 ms for 12 s after a burst (GET version, GET a trace, POST a span)
idle    CPU and wake-ups of a server that answered nothing big, 30 s
time    two bursts and a rest: under 30 s
"""
import glob, http.client, json, os, random, re, shutil, subprocess, sys, tempfile, threading, time, urllib.request

BIN = os.path.realpath(sys.argv[1])
BIG, SMALL, BASE = 'ab' * 16, 'ef' * 16, 1793500000000
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
random.seed(1)
WORDS = [bytes(random.choices(b'abcdefghijklmnopqrstuvwxyz', k=random.randint(3, 9))).decode() for _ in range(5000)]
NAME = os.path.basename(sys.argv[1])


class Server:
    def __enter__(s):
        s.dir = tempfile.mkdtemp(prefix='giveback-'); s.log = s.dir + '/log'
        with open(s.log, 'w') as f:
            s.p = subprocess.Popen([BIN, '--dir', s.dir + '/store', '--durability', 'none', '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0'], stdout=f, stderr=f)
        for _ in range(3000):
            m = re.search(r'Send traces +http://127\.0\.0\.1:(\d+)', open(s.log).read())
            if m: s.port = int(m.group(1)); return s
            time.sleep(.02)
        raise SystemExit('no start: ' + open(s.log).read())
    def __exit__(s, *_): s.p.kill(); s.p.wait(); shutil.rmtree(s.dir)
    def ask(s, path, body=None):
        r = urllib.request.Request(f'http://127.0.0.1:{s.port}{path}', data=body, headers={'content-type': 'application/json'})
        with opener.open(r, timeout=600) as f:
            while f.read(1 << 20): pass
    def mem(s):
        t = open(f'/proc/{s.p.pid}/status').read()
        return {k: int(re.search(k + r':\s+(\d+)', t).group(1)) // 1024 for k in ('RssAnon', 'VmRSS', 'VmHWM')}
    def stat(s):
        a = open(f'/proc/{s.p.pid}/stat').read().rsplit(')', 1)[1].split()
        return (int(a[11]) + int(a[12])) / 100, int(a[7])  # CPU seconds, minor page faults
    def fill(s, mb, trace=BIG, off=0):
        for i in range(mb // 2):
            s.ask('/v1/traces', body([(trace, off + i * 100 + j + 1, BASE + i * 100 + j, ' '.join(random.choices(WORDS, k=2900))) for j in range(100)]))
    def burst(s, n, path='/v1/traces/' + BIG, data=None): together([lambda: s.ask(path, data)] * n)


def body(spans):
    at = lambda k, v: {'key': k, 'value': {'stringValue': v}}
    return json.dumps({'resourceSpans': [{'scopeSpans': [{'spans': [{'traceId': t, 'spanId': '%016x' % i, 'name': 'chat', 'kind': 1, 'startTimeUnixNano': str(ms * 10**6), 'endTimeUnixNano': str((ms + 5) * 10**6),
        'attributes': [at('gen_ai.operation.name', 'chat'), at('input.value', text)]} for t, i, ms, text in spans]}]}]}).encode()

def together(work):
    th = [threading.Thread(target=f) for f in work]; [t.start() for t in th]; [t.join() for t in th]

def pct(v):
    v = sorted(v); return f'n={len(v)} p50 {v[len(v) // 2]:.2f} p99 {v[min(len(v) - 1, int(len(v) * .99))]:.2f} max {v[-1]:.2f} ms'

def step(s, tag, f, rest=15):
    open(f'/proc/{s.p.pid}/clear_refs', 'w').write('5')  # VmHWM starts again
    c, pf = s.stat(); f(); m = s.mem(); c2, pf2 = s.stat(); time.sleep(rest); r = s.mem()
    print(f"  {tag:32} RssAnon at the end {m['RssAnon']:5}, {rest} s later {r['RssAnon']:5} | VmRSS {r['VmRSS']:5} | VmHWM {r['VmHWM']:5} MB | cpu {c2 - c:5.1f} s | page faults {(pf2 - pf) // 1000}k", flush=True)

def rest(more):
    with Server() as s:
        s.fill(100)
        for k in range(more // 100): s.fill(100, '%032x' % (k + 1), (k + 1) * 10**6)
        time.sleep(20); print(NAME, f'store of {100 + more} MB of text; at rest after its load:', s.mem(), flush=True)
        for i in (1, 2, 3): step(s, f'burst {i}: 16 x a 100 MB trace', lambda: s.burst(16))
        step(s, 'one 100 MB trace', lambda: s.burst(1))
        step(s, '4 exports of the store at once', lambda: s.burst(4, '/v1/export', b'{}'))
        texts = [bytes(random.choices(b'abcdefghijklmnopqrstuvwxyz ', k=17000)).decode() for _ in range(50)]
        big = [body([('%032x' % (0xee0000 + b * 10 + j % 10), b * 10**4 + j + 1, BASE + j, texts[(b + j) % 50][b:]) for j in range(3000)]) for b in range(8)]
        step(s, '8 bodies of 51 MB at once', lambda: together([lambda b=b: s.ask('/v1/traces', b) for b in big]))

def trim(rounds, mb):
    with Server() as s:
        s.fill(mb); s.ask('/v1/traces', body([(SMALL, 7, BASE, 'x')])); time.sleep(15)
        c = http.client.HTTPConnection('127.0.0.1', s.port, timeout=60); c.connect(); statm = open(f'/proc/{s.p.pid}/statm')
        def rss(): statm.seek(0); return int(statm.read().split()[1]) * 4 // 1024
        def one(i):
            t = time.time(); c.request('GET', ('/v1/version', '/v1/traces/' + SMALL)[i % 2]); c.getresponse().read(); return (time.time() - t) * 1e3
        during, first, quiet, worst = [], [], [], []
        for _ in range(rounds):
            one(0); s.burst(16); end = time.time(); time.sleep(.9); a = rss()
            while rss() > a - 10:  # no request: only /proc, every 0.5 ms
                if time.time() - end > 25: raise SystemExit('no trim in 25 s')
                time.sleep(.0005)
            v, last, still = [], rss(), time.time()
            while time.time() - still < .03:
                v.append(one(len(v))); r = rss()
                if r < last - 1: last, still = r, time.time()
            first.append(v[0]); worst.append(round(max(v), 1)); during += v; time.sleep(.5); quiet += [one(i) for i in range(100)]
        print(NAME, f'{rounds} trims after 16 x a {mb} MB trace; back to back requests:\n  in the trim     {pct(during)}\n  the first of it {pct(first)}\n  at rest         {pct(quiet)}\n  the slowest of each trim {worst}')

def steady():
    with Server() as s:
        s.fill(100); s.ask('/v1/traces', body([(SMALL, 7, BASE, 'x')])); time.sleep(15); s.burst(16); a = s.mem()
        c = http.client.HTTPConnection('127.0.0.1', s.port, timeout=60); t0 = time.time(); v = []
        for i in range(2400):
            due = t0 + i * .005; time.sleep(max(0, due - time.time()))
            c.request(*[('GET', '/v1/version'), ('GET', '/v1/traces/' + SMALL), ('POST', '/v1/traces', body([('%032x' % (0xcd0000 + i), i + 1, BASE, 'x')]), {'content-type': 'application/json'})][i % 3])
            c.getresponse().read(); v.append((time.time() - due) * 1e3)
        m = s.mem(); time.sleep(12); print(NAME, 'one request each 5 ms after a burst:', pct(v), '| RssAnon', a['RssAnon'], '->', m['RssAnon'], '-> 12 s with no request', s.mem()['RssAnon'], 'MB')

def idle():
    with Server() as s:
        def g():
            t = glob.glob(f'/proc/{s.p.pid}/task/*')
            return sum(int(open(x + '/schedstat').read().split()[0]) for x in t) / 1e6, sum(int(re.search(r'\nvoluntary\S+\s+(\d+)', open(x + '/status').read()).group(1)) for x in t)
        s.fill(4); time.sleep(20); a = g(); time.sleep(30); b = g(); print(NAME, f'idle for 30 s: cpu {b[0] - a[0]:.2f} ms, wake-ups {b[1] - a[1]}')

def quick():
    with Server() as s:
        s.fill(50); time.sleep(3); print(NAME)
        for i in (1, 2): step(s, f'burst {i}: 16 x a 50 MB trace', lambda: s.burst(16), 5)

what, n = sys.argv[2], [int(x) for x in sys.argv[3:]]
{'rest': lambda: rest(*(n or [0])), 'trim': lambda: trim(*(n + [12, 100][len(n):])), 'steady': steady, 'idle': idle, 'time': quick}[what]()
