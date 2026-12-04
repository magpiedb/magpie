# ANU-84 second review, F78: the memory the server keeps after requests with very long lists of small messages,
# against ordinary batches. macOS only (`vmmap --summary`: the physical footprint, and the freed large blocks that
# the system allocator keeps: "MALLOC_LARGE (empty)", dirty). Made-up bytes, no text.
#   python3 results/anu84-hardening/allocator-retention.py target/release/magpie-server > results/anu84-hardening/allocator-retention.json
import json, os, socket, subprocess, sys, tempfile, time, urllib.request

binary = sys.argv[1]

def varint(n):
    out = b''
    while True:
        b, n = n & 0x7f, n >> 7
        if n: out += bytes([b | 0x80])
        else: return out + bytes([b])

def field(num, p): return bytes([(num << 3) | 2]) + varint(len(p)) + p
def kv(k, v): return field(1, k.encode()) + field(2, field(1, v.encode()))
def ids(i): return field(1, (i + 1).to_bytes(16, 'big')) + field(2, (i + 1).to_bytes(8, 'big'))
def times(i): return b'\x39' + (1700000000000000000 + i).to_bytes(8, 'little') + b'\x41' + (1700000001000000000 + i).to_bytes(8, 'little')

def long_list(n):  # one span with n attributes that have no key and no value
    return field(1, field(2, field(2, ids(0) + field(5, b'x') + times(0) + b'\x4a\x00' * n)))

def batch():  # 8,192 spans with 10 short attributes each: the size of a Collector batch
    spans = b''.join(field(2, ids(i) + field(5, b'chat gpt-4o') + times(i) + b''.join(field(9, kv(f'attr.{j}', f'value-{j}-{i % 97}')) for j in range(10))) for i in range(8192))
    return field(1, field(1, field(1, kv('service.name', 'svc'))) + field(2, field(1, field(1, b'scope')) + spans))

def port():
    s = socket.socket(); s.bind(('127.0.0.1', 0)); p = s.getsockname()[1]; s.close(); return p

def memory(pid):
    out = subprocess.run(['vmmap', '--summary', str(pid)], capture_output=True, text=True).stdout.splitlines()
    foot = next(l for l in out if l.startswith('Physical footprint:')).split(':')[1].strip()
    empty = next((l.split()[4] for l in out if l.startswith('MALLOC_LARGE (empty)')), '0')
    return {'footprint': foot, 'freed_large_kept_dirty': empty}

def run(body, times_sent):
    with tempfile.TemporaryDirectory() as d:
        p, g = port(), port()
        srv = subprocess.Popen([binary, '--dir', os.path.join(d, 'store'), '--durability', 'none', '--no-ui', '--http-addr', f'127.0.0.1:{p}', '--grpc-addr', f'127.0.0.1:{g}'], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            while True:
                try: urllib.request.urlopen(f'http://127.0.0.1:{p}/healthz', timeout=1); break
                except Exception: time.sleep(0.1)
            seen = {'0': memory(srv.pid)}
            for i in range(1, times_sent + 1):
                urllib.request.urlopen(urllib.request.Request(f'http://127.0.0.1:{p}/v1/traces', data=body, headers={'content-type': 'application/x-protobuf'}), timeout=300).read()
                if i % 10 == 0 or i == times_sent: seen[str(i)] = memory(srv.pid)
            return {'body_bytes': len(body), 'after_requests': seen}
        finally:
            srv.terminate(); srv.wait()

print(json.dumps({
    'commit': subprocess.run(['git', 'rev-parse', '--short', 'HEAD'], capture_output=True, text=True).stdout.strip(),
    'date': time.strftime('%Y-%m-%dT%H:%M:%SZ', time.gmtime()),
    'machine': f"{subprocess.run(['uname', '-m'], capture_output=True, text=True).stdout.strip()}, macOS {subprocess.run(['sw_vers', '-productVersion'], capture_output=True, text=True).stdout.strip()}",
    'one_span_1000000_empty_attributes': run(long_list(1_000_000), 30),
    'batch_8192_spans_10_attributes': run(batch(), 30),
    'one_span_3500000_empty_attributes_one_after_another': run(long_list(3_500_000), 16),
}, indent=1))
