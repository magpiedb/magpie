# The strong Q4 check of bench/fair.mjs for the Python harnesses (bench/chdb, bench/python); keep the two the same.
# bench/q4-ref.mjs writes <data>/q4-ref.ndjson: the data lines of the traces in truth.q4_traces, checked against the
# truth's counts and bytes. Every span read back must be one of its trace's lines with all 14 fields EQUAL
# (str ==, integers exactly, None), and no span twice or missing. Run it OUTSIDE the timed part.
import decimal
import hashlib
import json
import math
import os
import re
import subprocess
import sys
import time

FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
          'inputTokens', 'outputTokens', 'error', 'input', 'output']
NUM = {'startedAt', 'endedAt', 'inputTokens', 'outputTokens'}
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def load_q4_ref(data_dir):
    """traceId -> (line bytes, {spanId: the data's span}). Makes the file with node if it is missing."""
    q4 = json.load(open(os.path.join(data_dir, 'truth.json'))).get('q4_traces')
    if not isinstance(q4, list) or not q4:  # an empty sample would let Q4 pass with nothing checked
        raise ValueError(f'{data_dir}/truth.json: q4_traces is empty, Q4 cannot be checked')
    f = os.path.join(data_dir, 'q4-ref.ndjson')
    if not os.path.exists(f):
        subprocess.run(['node', os.path.join(ROOT, 'bench', 'q4-ref.mjs'), os.path.basename(os.path.normpath(data_dir))], check=True)
    ref = {}
    with open(f, 'rb') as fh:
        for line in fh.read().split(b'\n'):
            if not line:
                continue
            o = json.loads(line)
            b, spans = ref.setdefault(o['traceId'], (0, {}))
            spans[o['spanId']] = o
            ref[o['traceId']] = (b + len(line) + 1, spans)
    return ref


_INT_STR = re.compile(r'-?(0|[1-9][0-9]*)')


def _int_of(v):
    """An integer field read back, or None when it is not an integer: bool, '', fractions, nan and inf are refused
    BEFORE any conversion (int(True) is 1, int(1.9) is 1). A driver string of digits is parsed on purpose. A float or
    Decimal with an integer value passes (JS cannot tell 1.0 from 1, so fair.mjs cannot refuse it either)."""
    if isinstance(v, bool):
        return None
    if isinstance(v, int):
        return v
    if isinstance(v, str):
        return int(v) if _INT_STR.fullmatch(v) else None
    if isinstance(v, float):
        return int(v) if math.isfinite(v) and v.is_integer() and abs(v) <= 2 ** 53 else None
    if isinstance(v, decimal.Decimal):
        return int(v) if v.is_finite() and v == v.to_integral_value() else None
    return None


def _same(f, got, want):
    if got is None or want is None:
        return got is None and want is None
    if f in NUM:
        g = _int_of(got)
        return g is not None and type(want) is int and g == want
    return type(got) is str and got == want


def check_q4_trace(ref, rows, t):
    """rows: the spans (dicts with the 14 keys) one engine call returned for trace t of truth.q4_traces. (ok, why)."""
    tid = t['traceId']
    r = ref.get(tid)
    if r is None or len(r[1]) != t['spans'] or r[0] != t['bytes']:
        return False, f'q4-ref.ndjson does not fit the truth for trace {tid}: delete it and run again'
    if len(rows) != t['spans']:
        return False, f"trace {tid}: {len(rows)} spans, truth {t['spans']}"
    seen = set()
    for s in rows:
        want = r[1].get(s.get('spanId'))
        if want is None or s['spanId'] in seen:
            return False, f"trace {tid}: span {s.get('spanId')} is not in the trace or comes twice"
        seen.add(s['spanId'])
        for f in FIELDS:
            if not _same(f, s.get(f), want[f]):
                return False, f"trace {tid} span {s['spanId']}: {f} differs from the data"
    return True, ''


QUERY_IDS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8']


def run_queries(Q, unsupported=None, extra=None, runs=8, digits=2):
    """The 8 runs of each query, as runQueries in bench/fair.mjs. A query function builds the whole answer (engine
    calls, client work); the clock stops when it returns. It returns its check, a function () -> (ok, note) that
    compares with the truth AFTER the clock stopped. Q4 returns {'ms': median per trace, 'check': fn}.
    unsupported: {'Q6': 'why'} declared on purpose. Every id of QUERY_IDS gets a record; a missing one is a FAIL."""
    unsupported, extra = unsupported or {}, extra or {}
    unknown = [k for k in Q if k not in QUERY_IDS]
    if unknown:
        raise ValueError(f'run_queries: unknown queries {unknown}')
    queries = {}
    for qid in QUERY_IDS:
        if qid in unsupported:
            queries[qid] = {'ok': False, 'status': 'unsupported', 'cold_ms': None, 'warm_ms': [], 'note': f'not supported: {unsupported[qid]}'}
            print(qid, 'n/a ', queries[qid]['note'], flush=True)
            continue
        if qid not in Q:
            queries[qid] = {'ok': False, 'status': 'fail', 'cold_ms': None, 'warm_ms': [], 'note': 'missing: the harness has no such query'}
            print(qid, 'FAIL', queries[qid]['note'], flush=True)
            continue
        times, ok, note = [], True, ''
        for _ in range(runs):
            t0 = time.perf_counter()
            t = None
            try:
                out = Q[qid]()
                t = (time.perf_counter() - t0) * 1000  # the clock stops here: what follows is the check
                if callable(out):
                    res = out()
                else:
                    t, res = out['ms'], out['check']()
            except Exception as e:  # a failed query stays in the output
                if t is None:
                    t = (time.perf_counter() - t0) * 1000
                res = (False, error_note(e))
            times.append(t)
            if not res[0] and ok:
                note = res[1]  # keep the first failure
            ok = ok and res[0] is True
            if ok:
                note = res[1]
        how = dict(extra.get(qid, {}))
        add = how.pop('note', None)
        queries[qid] = {'ok': ok, 'status': 'ok' if ok else 'fail', 'cold_ms': round(times[0], digits),
                        'warm_ms': [round(x, digits) for x in times[1:]], 'note': f'{note}; {add}' if add else note, **how}
        print(qid, 'ok  ' if ok else 'FAIL', queries[qid]['note'], flush=True)
    return queries


def error_note(e, code='QUERY_ERROR'):
    """As errorNote in bench/fair.mjs: a fixed code, the sha256 and the length of the message, never its text (it can
    quote the data). The text goes to stderr only."""
    msg = str(e)
    h = hashlib.sha256(msg.encode('utf-8', 'surrogatepass')).hexdigest()[:16]
    print(f'{code} sha256={h}: {msg}', file=sys.stderr, flush=True)
    return f"error {code}: message sha256={h}, {len(msg.encode('utf-8', 'surrogatepass'))} bytes (the text is on stderr only)"


def check_settings(want, got, what):
    """As checkSettings in bench/fair.mjs: the query process reads the cache settings back before the first timed query;
    a value that is not the one asked for raises (the harness exits 1 before any time). Returns the values read."""
    bad = [(k, v) for k, v in want.items() if got.get(k) is None or str(got[k]) != str(v)]
    if bad:
        raise ValueError(f"{what}: cache setting not as required: {', '.join(f'{k}={got.get(k)} (want {v})' for k, v in bad)}")
    return {k: got[k] for k in want}


def peak_rss_bytes():
    """getrusage ru_maxrss of this process (bytes on macOS, KiB on Linux): the engine runs in it. Counts mapped file
    pages too, so it is not the engine's own heap (docs/agents/lessons.md)."""
    import resource
    m = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return m if sys.platform == 'darwin' else m * 1024


def _disk_cli(*args):
    """bench/fair-disk.mjs: ONE implementation of the disk inventory for the JS, Rust and Python harnesses."""
    out = subprocess.run(['node', os.path.join(ROOT, 'bench', 'fair-disk.mjs'), *args], check=True, capture_output=True, text=True)
    return json.loads(out.stdout)


def disk_snapshot(engine, phase, published, roots):
    """A snapshot of the store's folder(s): W, A, and L = published ({bytes, exact, method} or {bytes: None, reason})."""
    return _disk_cli('snapshot', engine, phase, json.dumps(published), *roots)


def disk_fields(snapshots, legacy_bytes, legacy_note):
    """The result fields of the disk contract (diskFields in bench/fair-disk.mjs)."""
    return _disk_cli('fields', json.dumps({'snapshots': snapshots, 'legacy': {'bytes': legacy_bytes, 'note': legacy_note}}))


def named_files(paths):
    """L of an engine whose manifest names files: the sum of their lengths, each (dev, inode) once. A named file that
    is missing raises (never 0)."""
    seen, total = set(), 0
    for p in paths:
        s = os.stat(p)
        if (s.st_dev, s.st_ino) in seen:
            continue
        seen.add((s.st_dev, s.st_ino))
        total += s.st_size
    return {'bytes': total, 'files': len(seen)}


def runtime_fields(ingest_peak_rss, packages):
    return {'runtime': {'python': sys.version.split()[0], 'host': f'{sys.platform} {os.uname().machine}', 'packages': packages,
                        'memory': {'ingest_peak_rss_bytes': ingest_peak_rss, 'query_peak_rss_bytes': peak_rss_bytes(),
                                   'method': 'getrusage ru_maxrss of the harness process, the engine runs in it; counts mapped file pages, not the engine heap; no memory cap is set (macOS has none per process)'}}}


def active_parts_published(read_parts, tries=3, sleep=time.sleep):
    """L of a ClickHouse-family store from its catalog (bench/chdb; review B7): every regular file under the folders of
    the ACTIVE parts, each inode once. read_parts() -> {'parts': [{'path', 'bytes_on_disk'}], 'merges': running merges}.
    The part list is read before and after the walk. Merges running, a list that changed, a part folder that is missing
    or cannot be read (os.walk raises here: by default it skips errors), no file at all, or files that add up to less
    than the catalog's bytes_on_disk give {'bytes': None, 'reason': ...}: never an exact number with files left out."""
    last = 'not tried'
    for i in range(tries):
        if i:
            sleep(1)
        before = read_parts()
        if before['merges']:
            last = f"{before['merges']} merge(s) running"
            continue
        parts = before['parts']
        if not parts:
            return {'bytes': None, 'reason': 'no active part in system.parts'}
        files = []

        def fail(e):
            raise e
        try:
            for p in parts:
                if not os.path.isdir(p['path']):
                    raise FileNotFoundError(p['path'])
                for dp, _, names in os.walk(p['path'], onerror=fail):
                    files += [os.path.join(dp, n) for n in names]
            got = named_files(files)
        except OSError as e:
            return {'bytes': None, 'reason': f'a file or folder of an active part could not be read ({type(e).__name__}): the part list is not on disk as the catalog says'}
        after = read_parts()
        key = lambda r: sorted((p['path'], int(p['bytes_on_disk'])) for p in r['parts'])
        if after['merges'] or key(after) != key(before):
            last = 'the active parts changed during the walk'
            continue
        catalog = sum(int(p['bytes_on_disk']) for p in parts)
        if not files or got['bytes'] < catalog:
            return {'bytes': None, 'reason': f"the files of the active parts ({got['bytes']} bytes, {got['files']} files) are less than their bytes_on_disk ({catalog}): files are missing"}
        return {**got, 'exact': True,
                'method': 'st_size of every regular file under the paths of the active parts in system.parts, each inode once; the part list read before and after the walk, equal, no merge running',
                'cross_check': {'sum_bytes_on_disk': catalog, 'active_parts': len(parts)}}
    return {'bytes': None, 'reason': f'the active parts did not hold still in {tries} reads: {last}'}


def run_fields():
    """The run this result belongs to (bench/run-fair.sh, review B4): the manifest accepts a result file only with its
    own run id and config hash."""
    return {'fair_run': {'run_id': os.environ.get('FAIR_RUN_ID'), 'config_sha256': os.environ.get('FAIR_CONFIG_SHA256')}}
