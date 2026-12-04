# ANU-84, the re-check (Opus) of 0cd08d6: its OTLP/JSON bodies on the real server (D275). Peak footprint (macOS
# /usr/bin/time -l) of a fresh server per case, and for the repeated case the memory kept after 16 requests (vmmap
# --summary). Made-up bytes, no text. Server defaults. A measure of direction on one machine; run it on the commit
# before the fix and after it, back to back:
#   python3 results/anu84-hardening/recheck-probes.py target/release/magpie-server > results/anu84-hardening/recheck-probes.json
import json, os, re, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request

binary = sys.argv[1]

def port():
    s = socket.socket(); s.bind(('127.0.0.1', 0)); p = s.getsockname()[1]; s.close(); return p

def wrap(attrs): return ('{"resourceSpans":[{"scopeSpans":[{"spans":[{"traceId":"0102030405060708090a0b0c0d0e0f10","spanId":"0102030405060708","name":"s","attributes":%s}]}]}]}' % attrs).encode()
# A1: an attribute in the array form ["k", value], its value 30 nested arrayValues as [[..]], 100 lists of 10,000 zeros.
zeros = '[' + ','.join(['0'] * 10000) + ']'
v = '{"zz":[%s]}' % ','.join([zeros] * 100)
for _ in range(30):
    v = '{"arrayValue":[[%s]]}' % v
array_form = wrap('[["k",%s]]' % v)
# D: 16 MiB of spans written as [].
empty_array_spans = ('{"resourceSpans":[{"scopeSpans":[{"spans":[%s]}]}]}' % ','.join(['[]'] * 5_592_000)).encode()
# C: 800,000 spans written as {} (2.4 MB), 16 times.
empty_spans = ('{"resourceSpans":[{"scopeSpans":[{"spans":[%s]}]}]}' % ','.join(['{}'] * 800_000)).encode()
# B: an ordinary dense batch of 15 MiB: 8,872 spans with 40 small int attributes each.
def i(k, n): return '{"key":"%s","value":{"intValue":"%d"}}' % (k, n)
attrs = ','.join(i('a%d' % j, j) for j in range(40))
spans, size = [], 0
while size < (15 << 20):
    n = len(spans) + 1
    s = '{"traceId":"%032x","spanId":"%016x","name":"op","kind":2,"startTimeUnixNano":"1733200000000000000","endTimeUnixNano":"1733200000123000000","attributes":[%s]}' % (n, n, attrs)
    spans.append(s); size += len(s) + 1
dense = ('{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"svc"}}]},"scopeSpans":[{"spans":[%s]}]}]}' % ','.join(spans)).encode()

def post(p, body):
    try:
        with urllib.request.urlopen(urllib.request.Request(f'http://127.0.0.1:{p}/v1/traces', data=body, headers={'content-type': 'application/json'}), timeout=600) as r:
            text = r.read().decode('utf-8', 'replace')
            return r.status, 'rejectedSpans' if 'rejectedSpans' in text else ''
    except urllib.error.HTTPError as e:
        text = e.read().decode('utf-8', 'replace')
        why = [w for w in ('DECODE_TOO_LARGE', 'TOO_MANY_SPANS', 'LIST_TOO_LONG', 'an array directly in an array', 'bad OTLP/JSON body') if w in text]
        return e.code, why[0] if why else ''

def memory(pid):
    out = subprocess.run(['vmmap', '--summary', str(pid)], capture_output=True, text=True).stdout.splitlines()
    foot = next(l for l in out if l.startswith('Physical footprint:')).split(':')[1].strip()
    empty = next((l.split()[4] for l in out if l.startswith('MALLOC_LARGE (empty)')), '0')
    return {'footprint': foot, 'freed_large_kept_dirty': empty}

def run(body, times=1):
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
            code, why = post(p, body)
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
    'binary_commit': sys.argv[2] if len(sys.argv) > 2 else subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], capture_output=True, text=True).stdout.strip(),
    'date': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
    'machine': subprocess.run(['uname', '-m'], capture_output=True, text=True).stdout.strip() + f", {int(subprocess.run(['sysctl', '-n', 'hw.memsize'], capture_output=True, text=True).stdout) >> 30} GiB",
    'idle': run(b'', 0),
    'a1_array_form_attribute_30_nested_array_values': run(array_form),
    'd_16_mib_of_spans_as_empty_arrays': run(empty_array_spans),
    'c_800000_empty_spans_16_times': run(empty_spans, 16),
    'b_dense_batch_15_mib_8872_spans_40_int_attributes': run(dense),
}, indent=1))
