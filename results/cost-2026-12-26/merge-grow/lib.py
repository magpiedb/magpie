"""What the scripts of this folder share: made-up spans, one HTTP client, one server, and what the kernel and
meta.json say about it. No real data."""
import http.client, json, os, random, shutil, statistics, subprocess, time

rnd = random.Random(7)
WORDS = [''.join(rnd.choice('abcdefghijklmnopqrstuvwxyz') for _ in range(rnd.randint(3, 10))) for _ in range(30000)]
hx = lambda n: ''.join(rnd.choice('0123456789abcdef') for _ in range(n))


def text(n):
    s = ' '.join(WORDS[int(len(WORDS) * rnd.random() ** 3)] for _ in range(n))
    return s + ' zqcommon' if rnd.random() < 0.025 else s


def at(k, v):
    return {'key': k, 'value': {'stringValue': v} if isinstance(v, str) else {'intValue': str(v)}}


def span(trace, sid, parent, t=None, words=70, n=0):
    t = t or time.time_ns()
    s = {'traceId': trace, 'spanId': sid, 'name': 'chat', 'startTimeUnixNano': str(t - 10**8), 'endTimeUnixNano': str(t),
         'attributes': [at('gen_ai.operation.name', 'chat'), at('gen_ai.request.model', rnd.choice(['m1', 'm2', 'm3'])),
                        at('gen_ai.usage.input_tokens', rnd.randint(10, 9999)), at('session.id', f's{n // 100}'), at('user.id', f'user_{rnd.randint(0, 500)}'),
                        at('gen_ai.input.messages', text(words)), at('gen_ai.output.messages', text(words))],
         'status': {'code': 2} if rnd.random() < 0.02 else {}}
    return s | ({'parentSpanId': parent} if parent else {})


def body(spans):
    return json.dumps({'resourceSpans': [{'resource': {'attributes': [at('service.name', 'bot')]}, 'scopeSpans': [{'scope': {'name': 'x'}, 'spans': spans}]}]}).encode()


class Load:
    """Spans for a steady load: traces of 12 spans, 30 s of traces open at once, each span goes to a random open one.
    TWICE=<seconds>: each span comes at its start, with no end and no output, and again so many seconds later."""
    def __init__(self, rate, words=70):
        if not os.environ.get('OLD_TRACE'):  # with it, the first trace of the load goes on with a trace of the first store
            rnd.seed(rate + 1000)
        self.rate, self.words, self.open, self.n, self.twice, self.begun = rate, words, [], 0, float(os.environ.get('TWICE') or 0), []

    def take(self, k):
        out = []
        for _ in range(k):
            if len(self.open) < max(2, int(self.rate * 30 / 12)):
                self.open.append([hx(32), hx(16), 0])
            o = rnd.choice(self.open)
            out.append(span(o[0], o[1] if o[2] == 0 else hx(16), '' if o[2] == 0 else o[1], words=self.words, n=self.n))
            o[2] += 1
            self.n += 1
            if o[2] >= 12:
                self.open.remove(o)
        if not self.twice:
            return out
        now = time.time()
        self.begun += [(now, s) for s in out]
        ended = [s for t, s in self.begun if now - t >= self.twice]
        self.begun = [(t, s) for t, s in self.begun if now - t < self.twice]
        return [{**{k: v for k, v in s.items() if k != 'endTimeUnixNano'}, 'attributes': s['attributes'][:-1]} for s in out] + ended


class Client:
    def __init__(self, port):
        self.port, self.c = port, None

    def go(self, path, b=None):
        for last in (False, True):
            try:
                self.c = self.c or http.client.HTTPConnection('127.0.0.1', self.port, timeout=120)
                if b is None:
                    self.c.request('GET', path)
                else:
                    self.c.request('POST', path, b if isinstance(b, bytes) else json.dumps(b), {'content-type': 'application/json'})
                r = self.c.getresponse()
                x = r.read()
                assert r.status == 200, (path, r.status, x[:300])
                return x
            except (http.client.HTTPException, OSError):
                self.c = None
                if last:
                    raise


def server(binary, d, port, extra=(), env=None):
    log = d.rstrip('/') + '.log'
    p = subprocess.Popen([binary, '--dir', d, '--http-addr', f'127.0.0.1:{port}', '--grpc-addr', f'127.0.0.1:{port + 500}', '--min-free-mb', '500', *extra],
                         env=env or os.environ, stdout=open(log, 'w'), stderr=subprocess.STDOUT)
    for _ in range(1200):
        try:
            Client(port).go('/healthz')
            return p
        except Exception:
            assert p.poll() is None, open(log).read()
            time.sleep(.05)
    raise SystemExit('no start: ' + open(log).read())


def stop(p):
    p.terminate()
    p.wait()


def used(pid):
    """(MB given to write calls, MB sent to the disk, CPU seconds) of a process so far"""
    io = dict(l.split(': ') for l in open(f'/proc/{pid}/io').read().splitlines())
    v = open(f'/proc/{pid}/stat').read().rsplit(')', 1)[1].split()
    return int(io['wchar']) / 1e6, int(io['write_bytes']) / 1e6, (int(v[11]) + int(v[12])) / os.sysconf('SC_CLK_TCK')


def segments(d):
    """(segments, live documents, deleted documents) of the spans and of traces/"""
    out = []
    for x in ('', 'traces/'):
        m = json.load(open(f'{d}/{x}meta.json'))['segments']
        dead = sum((s.get('deletes') or {}).get('num_deleted_docs', 0) for s in m)
        out.append((len(m), sum(s['max_doc'] for s in m) - dead, dead))
    return out


def base(binary, d, n=20000, port=19000):
    """A store whose growing segment has n spans."""
    if os.path.exists(d):
        return
    p, c, t0 = server(binary, d, port), Client(port), time.time_ns() - 3600 * 10**9
    for i in range(0, n, 500):
        ss = []
        while len(ss) < 500:
            t, r = hx(32), hx(16)
            ss += [span(t, r if j == 0 else hx(16), '' if j == 0 else r, t0 + (i + len(ss) + j) * 10**8, n=i + len(ss) + j) for j in range(10)]
        c.go('/v1/traces', body(ss))
    time.sleep(5)
    stop(p)


def copy_store(store, d):
    """A segment file never changes: a link is enough. The files that a store writes in place are copied."""
    def one(a, b):
        head = os.path.basename(a).split('.')[0]
        return (os.link if len(head) == 32 else shutil.copy2)(a, b)
    shutil.rmtree(d, ignore_errors=True)
    shutil.copytree(store, d, copy_function=one)


def sides(args):
    """name=binary ..."""
    return [a.split('=', 1) for a in args]


def machine_load():
    return 'load average %.1f %.1f %.1f' % os.getloadavg()


pct = lambda a, q: sorted(a)[min(len(a) - 1, int(len(a) * q))]
mean = statistics.mean
