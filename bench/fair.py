# The strong Q4 check of bench/fair.mjs for the Python harnesses (bench/chdb, bench/python); keep the two the same.
# bench/q4-ref.mjs writes <data>/q4-ref.ndjson: the data lines of the traces in truth.q4_traces, checked against the
# truth's counts and bytes. Every span read back must be one of its trace's lines with all 14 fields EQUAL
# (str ==, int ==, None), and no span twice or missing. Run it OUTSIDE the timed part.
import json
import os
import subprocess

FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
          'inputTokens', 'outputTokens', 'error', 'input', 'output']
NUM = {'startedAt', 'endedAt', 'inputTokens', 'outputTokens'}
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def load_q4_ref(data_dir):
    """traceId -> (line bytes, {spanId: the data's span}). Makes the file with node if it is missing."""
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


def _norm(f, v):
    if v is None:
        return None
    return int(v) if f in NUM else v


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
            v = _norm(f, s.get(f))
            if v != want[f] or type(v) is not type(want[f]):
                return False, f"trace {tid} span {s['spanId']}: {f} differs from the data"
    return True, ''
