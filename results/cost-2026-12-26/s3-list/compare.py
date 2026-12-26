"""Bytes that a read-only `magpie-server --s3` gets for its refreshes: two servers side by side on one bucket.

usage: MINIO_BIN=<minio> python3 compare.py <old magpie-server> <new magpie-server> [seconds per mode, default 20]

Starts a MinIO on 127.0.0.1, one writer (the old binary) and two readers, each behind its own proxy that counts the
requests and the bytes of the reply bodies. Every time of the server is 1/20 of its default (upload 0.5 s, lease 3 s,
grace 90 s, cleanup 30 s, refresh 0.25 s). First idle (no writes), then busy (a write every 0.2 s). At the end of each
mode both readers must show the newest state of the writer. Prints JSON. Never talks to AWS. Python standard library only.
"""
import http.client, http.server, json, os, shutil, signal, socket, socketserver, subprocess, sys, tempfile, threading, time

OLD, NEW = map(os.path.abspath, sys.argv[1:3])
SECONDS = int(sys.argv[3]) if len(sys.argv) > 3 else 20
KEYS = ('magpie-test-user', 'magpie-test-not-a-secret')  # the MinIO of this script, not real keys
ROOT = tempfile.mkdtemp(prefix='magpie-s3-list-')
ENV = {'PATH': os.environ['PATH'], 'HOME': ROOT, 'NO_PROXY': '*', 'AWS_ACCESS_KEY_ID': KEYS[0], 'AWS_SECRET_ACCESS_KEY': KEYS[1],
       'AWS_REGION': 'us-east-1', 'MINIO_ROOT_USER': KEYS[0], 'MINIO_ROOT_PASSWORD': KEYS[1], 'MINIO_BROWSER': 'off', 'MINIO_UPDATE': 'off'}
procs = []


def port():
    with socket.socket() as s:
        s.bind(('127.0.0.1', 0))
        return s.getsockname()[1]


def call(p, method, path, body=None):
    c = http.client.HTTPConnection('127.0.0.1', p, timeout=20)
    c.request(method, path, body, {'Content-Type': 'application/json'})
    r = c.getresponse()
    data = r.read()
    c.close()
    if r.status != 200:
        raise OSError(f'{method} {path}: {r.status}')
    return data


def wait(what, ok, seconds=30):
    end = time.time() + seconds
    while time.time() < end:
        try:
            if ok() is not False:
                return
        except OSError:
            pass
        time.sleep(.05)
    raise SystemExit(f'waited {seconds} s for {what}')


def run(name, args):
    p = subprocess.Popen(args, env=ENV, stdout=open(f'{ROOT}/{name}.log', 'w'), stderr=subprocess.STDOUT)
    procs.append(p)


def proxy(upstream):
    """(port, the replies so far: (kind, bytes of the body))"""
    replies = []

    class Handler(http.server.BaseHTTPRequestHandler):
        protocol_version = 'HTTP/1.1'

        def log_message(self, *_):
            pass

        def do_GET(self):
            c = http.client.HTTPConnection('127.0.0.1', upstream)
            c.putrequest('GET', self.path, skip_host=True, skip_accept_encoding=True)
            for k, v in self.headers.items():
                c.putheader(k, v)
            c.endheaders()
            r = c.getresponse()
            body = r.read()
            c.close()
            replies.append(('LIST' if 'list-type' in self.path else 'GET', len(body)))
            self.send_response_only(r.status)
            for k, v in r.getheaders():
                if k.lower() not in ('content-length', 'connection', 'transfer-encoding'):
                    self.send_header(k, v)
            self.send_header('Content-Length', str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    class Server(socketserver.ThreadingMixIn, http.server.HTTPServer):
        daemon_threads = True

    server = Server(('127.0.0.1', 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_address[1], replies


def server(name, binary, endpoint, args):
    p = port()
    run(name, [binary, '--http-addr', f'127.0.0.1:{p}', '--grpc-addr', f'127.0.0.1:{port()}', '--s3', 's3://bkt/p', '--s3-endpoint', f'http://127.0.0.1:{endpoint}'] + args)
    wait(f'{name} to start (its log: {ROOT}/{name}.log)', lambda: call(p, 'GET', '/v1/storage'))
    return p


def status(p):
    return json.loads(call(p, 'GET', '/v1/storage'))


writes = 0


def write(p):
    global writes
    writes += 1
    span = {'traceId': f'{writes:032x}', 'spanId': f'{writes:016x}', 'name': 'chat', 'kind': 1, 'startTimeUnixNano': str(1764000000000000000 + writes), 'endTimeUnixNano': str(1764000001000000000 + writes)}
    call(p, 'POST', '/v1/traces', json.dumps({'resourceSpans': [{'resource': {'attributes': []}, 'scopeSpans': [{'scope': {'name': 'x'}, 'spans': [span]}]}]}))


try:
    os.makedirs(f'{ROOT}/minio/bkt')
    s3 = port()
    run('minio', [os.environ['MINIO_BIN'], 'server', f'{ROOT}/minio', '--address', f'127.0.0.1:{s3}'])
    wait('MinIO', lambda: call(s3, 'GET', '/minio/health/ready'))
    time.sleep(1)
    w = server('writer', OLD, s3, ['--dir', f'{ROOT}/w', '--s3-upload-interval', '500ms', '--s3-lease', '3s', '--s3-gc-grace', '90s', '--s3-gc-interval', '30s'])
    for _ in range(20):
        write(w)
        time.sleep(.6)  # one manifest each
    readers = {}
    for name, binary in (('old', OLD), ('new', NEW)):
        pp, replies = proxy(s3)
        readers[name] = (server(name, binary, pp, ['--read-only', '--cache-dir', f'{ROOT}/cache-{name}', '--s3-refresh', '250ms']), replies)
    out = {'secondsPerMode': SECONDS, 'timesAreDividedBy': 20}
    for mode in ('idle', 'busy'):
        from_ = {n: (len(r), status(p)['refreshes']) for n, (p, r) in readers.items()}
        end = time.time() + SECONDS
        while time.time() < end:
            if mode == 'busy':
                write(w)
            time.sleep(.2)
        out[mode] = {}
        for n, (p, r) in readers.items():
            refreshes = status(p)['refreshes'] - from_[n][1]
            got = r[from_[n][0]:]
            lists = [b for k, b in got if k == 'LIST']
            out[mode][n] = {'refreshes': refreshes, 'lists': len(lists), 'listBytes': sum(lists), 'smallestList': min(lists), 'largestList': max(lists), 'manifestAndFileGets': len(got) - len(lists), 'manifestAndFileBytes': sum(b for k, b in got if k == 'GET')}
        for n, (p, _) in readers.items():  # the answer: every write is there
            wait(f'the {n} reader to have {writes} spans', lambda: status(p)['walSeq'] >= writes)
        out[mode]['bothReadersReachedWrite'] = writes
        out[mode]['objectsInManifestFolder'] = len(os.listdir(f'{ROOT}/minio/bkt/p/manifest'))
    print(json.dumps(out, indent=1))
finally:
    for p in reversed(procs):
        p.send_signal(signal.SIGTERM)
    for p in reversed(procs):
        try:
            p.wait(15)
        except subprocess.TimeoutExpired:
            p.kill()
    shutil.rmtree(ROOT, ignore_errors=True)
