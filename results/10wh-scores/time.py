# python3 time.py <old magpie-server> <new magpie-server> <store>:<score name> ...   Wall and CPU of the calls of F189.
# Opens a copy of each store with each server, asks each call once to warm it, then 2 or 15 times, and compares the answers.
import http.client, json, os, re, shutil, signal, subprocess, sys, tempfile, time

FIND, SUM = '/v1/traces/find', '/v1/scores/aggregate'

class Server:
    def __init__(s, binary, store, log):
        s.log = open(log, 'w+')
        s.p = subprocess.Popen([binary, '--dir', store, '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0', '--no-mcp'], stdout=s.log, stderr=s.log)
        while not (at := re.findall(r'http://127\.0\.0\.1:(\d+)', open(log).read())):
            assert s.p.poll() is None, open(log).read()
            time.sleep(.05)
        s.c = http.client.HTTPConnection('127.0.0.1', int(at[-1]), timeout=600)
    def ask(s, path, body):
        s.c.request('POST', path, json.dumps(body), {'content-type': 'application/json'})
        r = s.c.getresponse(); d = r.read()
        assert r.status == 200, (path, body, d[:300])
        return json.loads(d)
    def cpu(s): return time.clock_gettime_ns((~s.p.pid << 3) | 2) / 1e6
    def time(s, path, body):
        t = time.time(); answer = s.ask(path, body); first = time.time() - t
        n = 2 if first > .3 else 15
        wall, c = [], s.cpu()
        for _ in range(n):
            t = time.time(); s.ask(path, body); wall.append((time.time() - t) * 1e3)
        return answer, sorted(wall)[n // 2], (s.cpu() - c) / n
    def stop(s): s.p.send_signal(signal.SIGTERM); s.p.wait()

old, new, *stores = sys.argv[1:]
servers = [b if os.path.isfile(b) else os.path.join(b, 'target/release/magpie-server') for b in (old, new)]
print(f"{'store':8} {'call':42} {'old wall':>9} {'new wall':>9} {'old cpu':>9} {'new cpu':>9}  (ms, median and mean)")
for arg in stores:
    store, name = arg.rsplit(':', 1)
    with tempfile.TemporaryDirectory(dir=os.environ.get('TMP_DIR')) as tmp:
        shutil.copytree(store, tmp + '/s')
        said = []
        for i, b in enumerate(servers):
            s = Server(b, tmp + '/s', f'{tmp}/log{i}')
            s.ask(FIND, {'limit': 1})
            trace = s.ask(FIND, {'limit': 1})['traces'][0]['traceId']
            low, user, one = {'name': name, 'max': .3}, {'userId': 'user_7'}, {'traceId': trace}
            calls = [
                ('one trace + anyScore', FIND, {'filter': one, 'anyScore': [{'name': name}]}),
                ('one user + anyScore <= 0.3', FIND, {'filter': user, 'anyScore': [low]}),
                ('one user, no score (reference)', FIND, {'filter': user}),
                ('all traces + anyScore <= 0.3', FIND, {'anyScore': [low]}),
                ('sum of the scores of one user', SUM, {'score': {'name': name}, 'traces': user}),
                ('sum of all scores by trace name', SUM, {'score': {'name': name}, 'groupBy': {'traceField': 'name'}}),
            ]
            said.append([(what, *s.time(path, body)) for what, path, body in calls])
            s.stop()
        for (what, a, w0, c0), (_, b, w1, c1) in zip(*said):
            print(f"{os.path.basename(store):8} {what:42} {w0:9.2f} {w1:9.2f} {c0:9.2f} {c1:9.2f}  {'same answer' if a == b else 'THE ANSWERS DIFFER'}", flush=True)
            assert a == b
