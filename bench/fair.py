# The strong Q4 check of bench/fair.mjs for the Python harnesses (bench/chdb, bench/python); keep the two the same.
# bench/q4-ref.mjs writes <data>/q4-ref.ndjson: the data lines of the traces in truth.q4_traces, checked against the
# truth's counts and bytes. Every span read back must be one of its trace's lines with all 14 fields EQUAL
# (str ==, integers exactly, None), and no span twice or missing. Run it OUTSIDE the timed part.
import decimal
import json
import math
import os
import re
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
