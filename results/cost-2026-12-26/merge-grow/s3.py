#!/usr/bin/env python3
"""What a writer with an S3 copy sends, old against new, and what a server that starts from the bucket reads. A local MinIO
behind a proxy that counts. usage: s3.py <minio binary> <work folder> <spans/s> <seconds> <name=magpie-server> ..."""
import collections, http.server, socketserver, sys, threading
from lib import *
minio, work, rate, secs = sys.argv[1], sys.argv[2], float(sys.argv[3]), int(sys.argv[4])
S = sides(sys.argv[5:])
os.makedirs(work, exist_ok=True)
base(S[0][1], f'{work}/base')
root = f'{work}/s3'
shutil.rmtree(root, ignore_errors=True)
os.makedirs(root + '/minio/bkt')
user, key = 'magpie-test-user', 'magpie-test-not-a-secret'
env = {'PATH': os.environ['PATH'], 'HOME': root, 'AWS_ACCESS_KEY_ID': user, 'AWS_SECRET_ACCESS_KEY': key, 'AWS_REGION': 'us-east-1', 'MINIO_ROOT_USER': user, 'MINIO_ROOT_PASSWORD': key, 'NO_PROXY': '*'}
M = subprocess.Popen([minio, 'server', root + '/minio', '--address', '127.0.0.1:24000'], env=env, stdout=open(root + '/minio.log', 'w'), stderr=subprocess.STDOUT)
time.sleep(4)


def proxy(port):
    n = collections.defaultdict(lambda: [0, 0])

    class H(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'
        log_message = lambda *a: None

        def go(self):
            size = int(self.headers.get('Content-Length') or 0)
            b = self.rfile.read(size) if size else None
            c = http.client.HTTPConnection('127.0.0.1', 24000)
            c.putrequest(self.command, self.path, skip_host=True, skip_accept_encoding=True)
            for k, v in self.headers.items():
                c.putheader(k, v)
            c.endheaders(b)
            r = c.getresponse()
            out = r.read()
            x = n['LIST' if 'list-type' in self.path else self.command]
            x[0], x[1] = x[0] + 1, x[1] + len(out) + size
            self.send_response_only(r.status)
            for k, v in r.getheaders():
                if k.lower() not in ('content-length', 'connection', 'transfer-encoding'):
                    self.send_header(k, v)
            self.send_header('Content-Length', str(len(out) if self.command != 'HEAD' else r.getheader('Content-Length') or 0))
            self.end_headers()
            self.wfile.write(out)
            c.close()
        do_GET = do_PUT = do_POST = do_DELETE = do_HEAD = go

    class T(socketserver.ThreadingMixIn, http.server.HTTPServer):
        daemon_threads = True
    t = T(('127.0.0.1', port), H)
    threading.Thread(target=t.serve_forever, daemon=True).start()
    return n


snap = lambda n: {k: tuple(v) for k, v in n.items()}
P = []
for i, (name, binary) in enumerate(S):
    d = f'{root}/w-{name}'
    shutil.copytree(f'{work}/base', d)
    n = proxy(24100 + i)
    at_s3 = lambda port: ['--s3', f's3://bkt/{name}', '--s3-endpoint', f'http://127.0.0.1:{port}']
    P.append((name, binary, d, n, Client(24200 + i), server(binary, d, 24200 + i, at_s3(24100 + i), env)))
time.sleep(12)
start, seen, cold, load, sent, t0 = {x[0]: snap(x[3]) for x in P}, {x[0]: [] for x in P}, {x[0]: [] for x in P}, Load(rate), 0, time.time()


def reader(k):
    """A read-only server that starts from the bucket with an empty cache: the GETs until it is ready."""
    for i, (name, binary, *_) in enumerate(P):
        port, d = 24300 + 10 * k + i, f'{root}/r-{name}-{k}'
        n = proxy(port)
        log = open(d + '.log', 'w')
        p = subprocess.Popen([binary, '--read-only', '--cache-dir', d, '--s3', f's3://bkt/{name}', '--s3-endpoint', f'http://127.0.0.1:{port}', '--http-addr', f'127.0.0.1:{port + 100}', '--grpc-addr', f'127.0.0.1:{port + 600}'], env=env, stdout=log, stderr=subprocess.STDOUT)
        for _ in range(200):
            try:
                Client(port + 100).go('/healthz')
                break
            except Exception:
                assert p.poll() is None, open(d + '.log').read()
                time.sleep(.05)
        cold[name].append(snap(n).get('GET', (0, 0)))
        stop(p)
        shutil.rmtree(d, ignore_errors=True)


R, k = [], 0
while time.time() - t0 < secs:
    n = max(1, int(rate / 2))
    b = body(load.take(n))
    sent += n
    for name, _, d, _, c, _ in P:
        c.go('/v1/traces', b)
        seen[name].append(segments(d))
    if time.time() - t0 > (k + 1) * secs / 7 and k < 6:
        R.append(threading.Thread(target=reader, args=(k,)))
        R[-1].start()
        k += 1
    time.sleep(max(0, t0 + sent / rate - time.time()))
[r.join() for r in R]
time.sleep(12)
for name, _, d, n, c, p in P:
    x, s = snap(n), start[name]
    puts, gets = [a - b for a, b in zip(x['PUT'], s.get('PUT', (0, 0)))], cold[name]
    print(json.dumps({'side': name, 'spans_per_s': rate, 'seconds': round(time.time() - t0), 'spans': sent, 'put_requests': puts[0], 'uploaded_mb': round(puts[1] / 1e6, 1), 'span_segments_avg': round(mean(g[0][0] for g in seen[name]), 1), 'traces_segments_avg': round(mean(g[1][0] for g in seen[name]), 1),
                      'cold_start_gets': [g[0] for g in gets], 'cold_start_mb': [round(g[1] / 1e6, 1) for g in gets], 'machine': machine_load()}), flush=True)
for x in P:
    stop(x[5])
stop(M)
shutil.rmtree(root)
