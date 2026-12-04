# ANU-84 second review, F78: the peak memory of the server (macOS `/usr/bin/time -l`, peak memory footprint) while
# OTLP/protobuf bodies that cost much to decode arrive, one at a time and 16 at once. Made-up bytes, no text.
#   python3 results/anu84-hardening/decode-budget.py target/release/magpie-server > results/anu84-hardening/decode-budget.json
# A measure of direction on one machine: not a guarantee of a bound.
import json, os, re, socket, subprocess, sys, tempfile, threading, time, urllib.request

binary = sys.argv[1]

def varint(n):
    out = b''
    while True:
        b, n = n & 0x7f, n >> 7
        if n: out += bytes([b | 0x80])
        else: return out + bytes([b])

def field(num, payload):
    return bytes([(num << 3) | 2]) + varint(len(payload)) + payload

def request(scope_payload):
    return field(1, field(2, scope_payload))  # Request.resource_spans -> ResourceSpans.scope_spans

def empty_spans(limit):
    n = (limit - 32) // 2
    return request(b'\x12\x00' * n), n          # ScopeSpans.spans: n empty spans

def one_span_empty_attributes(n):
    span = field(1, b'\x11' * 16) + field(2, b'\x22' * 8) + field(5, b'x') + b'\x39' + (1700000000000000000).to_bytes(8, 'little') + b'\x4a\x00' * n
    return request(field(2, span))

def port():
    s = socket.socket(); s.bind(('127.0.0.1', 0)); p = s.getsockname()[1]; s.close(); return p

def post(p, body, out, i):
    req = urllib.request.Request(f'http://127.0.0.1:{p}/v1/traces', data=body, headers={'content-type': 'application/x-protobuf'})
    try:
        with urllib.request.urlopen(req, timeout=600) as r: out[i] = r.status
    except urllib.error.HTTPError as e:
        out[i] = e.code
    except Exception as e:
        out[i] = type(e).__name__

def run(body, copies, flags=()):
    with tempfile.TemporaryDirectory() as d:
        p, g = port(), port()
        log = open(os.path.join(d, 'time.log'), 'w')
        srv = subprocess.Popen(['/usr/bin/time', '-l', binary, '--dir', os.path.join(d, 'store'), '--durability', 'none', '--no-ui',
                                '--http-addr', f'127.0.0.1:{p}', '--grpc-addr', f'127.0.0.1:{g}', *flags], stdout=subprocess.DEVNULL, stderr=log)
        while True:
            try: urllib.request.urlopen(f'http://127.0.0.1:{p}/healthz', timeout=1); break
            except Exception: time.sleep(0.1)
        out = [None] * copies
        t0 = time.time()
        threads = [threading.Thread(target=post, args=(p, body, out, i)) for i in range(copies)]
        for t in threads: t.start()
        for t in threads: t.join()
        seconds = time.time() - t0
        srv.send_signal(2); srv.wait(); log.close()
        text = open(os.path.join(d, 'time.log')).read()
        peak = int(re.search(r'(\d+)\s+peak memory footprint', text).group(1))
        return {'copies': copies, 'answers': {str(s): out.count(s) for s in set(out)}, 'peak_footprint_bytes': peak, 'seconds_all_answered': round(seconds, 1)}

spans, n_spans = empty_spans(16 << 20)
attrs = one_span_empty_attributes(3_500_000)
idle = run(b'', 0)
result = {
    'commit': subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], capture_output=True, text=True).stdout.strip(),
    'date': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
    'machine': subprocess.run(['uname', '-m'], capture_output=True, text=True).stdout.strip() + f", {int(subprocess.run(['sysctl', '-n', 'hw.memsize'], capture_output=True, text=True).stdout) >> 30} GiB",
    'server': 'defaults: --max-body-bytes 16 MiB, --ingest-memory-mb 512, 16 writes at a time',
    'idle': idle,
    'empty_spans': {'body_bytes': len(spans), 'spans': n_spans, 'one': run(spans, 1), 'sixteen_at_once': run(spans, 16)},
    'one_span_3500000_empty_attributes': {'body_bytes': len(attrs), 'one': run(attrs, 1), 'sixteen_at_once': run(attrs, 16)},
}
print(json.dumps(result, indent=1))
