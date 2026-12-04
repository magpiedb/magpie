# ANU-84, the third review (Opus) of a0419e0, items 1 and 2: its bodies on the server after the fixes (D272, D273).
# Peak footprint (macOS /usr/bin/time -l) of a fresh server per case, and for the repeated case the memory kept after
# 16 requests (vmmap --summary). Made-up bytes, no text. Server defaults. A measure of direction on one machine.
#   python3 results/anu84-hardening/review3-probes.py target/release/magpie-server > results/anu84-hardening/review3-probes.json
import json, os, re, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request

binary = sys.argv[1]

def varint(n):
    out = b''
    while True:
        b, n = n & 0x7f, n >> 7
        if n: out += bytes([b | 0x80])
        else: return out + bytes([b])

def field(tag, inner): return varint((tag << 3) | 2) + varint(len(inner)) + inner

def port():
    s = socket.socket(); s.bind(('127.0.0.1', 0)); p = s.getsockname()[1]; s.close(); return p

zeros = '[' + ','.join(['0'] * 10000) + ']'
def lists(k): return '[' + ','.join([zeros] * k) + ']'
nested = '{"zz":%s}' % lists(100)
for _ in range(30):
    nested = '{"arrayValue":{"values":[%s]}}' % nested
otlp_nested = ('{"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":[{"key":"k","value":%s}]}]}]}]}' % nested).encode()
scores = ('{"scores":[{"traceId":"t","name":"n","value":1,"x":%s}]}' % lists(800)).encode()
def array_value_copies(copies, per):
    any_value = field(5, field(1, b'') * per) * copies
    span = field(1, bytes(range(1, 17))) + field(2, bytes(range(1, 9))) + field(5, b's') + field(9, field(1, b'k') + field(2, any_value))
    return field(1, field(2, field(2, span)))
repeated = array_value_copies(350, 10000)
control = array_value_copies(1, 10001)

def post(p, path, body, ct):
    try:
        with urllib.request.urlopen(urllib.request.Request(f'http://127.0.0.1:{p}{path}', data=body, headers={'content-type': ct}), timeout=600) as r:
            return r.status, r.read()[:0]
    except urllib.error.HTTPError as e:
        text = e.read().decode('utf-8', 'replace')
        code = re.search(r'(DECODE_TOO_LARGE|LIST_TOO_LONG|comes twice)', text)
        return e.code, code.group(1) if code else ''

def memory(pid):
    out = subprocess.run(['vmmap', '--summary', str(pid)], capture_output=True, text=True).stdout.splitlines()
    foot = next(l for l in out if l.startswith('Physical footprint:')).split(':')[1].strip()
    empty = next((l.split()[4] for l in out if l.startswith('MALLOC_LARGE (empty)')), '0')
    return {'footprint': foot, 'freed_large_kept_dirty': empty}

def run(path, body, ct, times=1):
    with tempfile.TemporaryDirectory() as d:
        p, g = port(), port()
        log = open(os.path.join(d, 'time.log'), 'w')
        srv = subprocess.Popen(['/usr/bin/time', '-l', binary, '--dir', os.path.join(d, 'store'), '--durability', 'none', '--no-ui',
                                '--http-addr', f'127.0.0.1:{p}', '--grpc-addr', f'127.0.0.1:{g}'], stdout=subprocess.DEVNULL, stderr=log)
        while True:
            try: urllib.request.urlopen(f'http://127.0.0.1:{p}/healthz', timeout=1); break
            except Exception: time.sleep(0.1)
        answers, kept = {}, None
        for _ in range(times):
            code, why = post(p, path, body, ct)
            key = f'{code} {why}'.strip()
            answers[key] = answers.get(key, 0) + 1
        if times > 1:
            server_pid = int(subprocess.run(['pgrep', '-P', str(srv.pid)], capture_output=True, text=True).stdout.split()[0])
            kept = memory(server_pid)
        srv.send_signal(2); srv.wait(); log.close()
        peak = int(re.search(r'(\d+)\s+peak memory footprint', open(os.path.join(d, 'time.log')).read()).group(1))
        out = {'body_bytes': len(body), 'requests': times, 'answers': answers, 'peak_footprint_bytes': peak}
        if kept: out['kept_after_the_requests'] = kept
        return out

print(json.dumps({
    'commit': subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], capture_output=True, text=True).stdout.strip(),
    'date': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
    'machine': subprocess.run(['uname', '-m'], capture_output=True, text=True).stdout.strip() + f", {int(subprocess.run(['sysctl', '-n', 'hw.memsize'], capture_output=True, text=True).stdout) >> 30} GiB",
    'idle': run('/healthz', b'', 'text/plain', 0),
    'otlp_json_30_nested_array_values': run('/v1/traces', otlp_nested, 'application/json'),
    'scores_800_lists_of_10000_zeros': run('/v1/scores', scores, 'application/json'),
    'protobuf_array_value_350_copies_of_10000_16_times': run('/v1/traces', repeated, 'application/x-protobuf', 16),
    'protobuf_one_list_of_10001': run('/v1/traces', control, 'application/x-protobuf'),
}, indent=1))
