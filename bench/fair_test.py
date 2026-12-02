# Self-test of bench/fair.py, the rules of the Python harnesses (bench/chdb, bench/python); the same cases as
# bench/fair-test.mjs. No engine, no data set. usage: python3 -I bench/fair_test.py   (exit 1 when a rule is broken)
import decimal
import json
import os
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import fair  # noqa: E402

failed = 0


def expect(cond, what):
    global failed
    print('pass' if cond else 'FAIL', what)
    failed += 0 if cond else 1


span = dict(traceId='t1', userId='u1', spanId='s1', parentSpanId=None, name='agent run', spanType='agent_run', model=None,
            startedAt=1700000000000, endedAt=1700000000123, inputTokens=1, outputTokens=0, error=None, input='hello world', output='')
with tempfile.TemporaryDirectory() as d:
    line = json.dumps(span, separators=(',', ':'))
    t = {'traceId': 't1', 'spans': 1, 'bytes': len(line.encode()) + 1}
    open(os.path.join(d, 'truth.json'), 'w').write(json.dumps({'q4_traces': [t]}))
    open(os.path.join(d, 'q4-ref.ndjson'), 'w').write(line + '\n')
    ref = fair.load_q4_ref(d)

    def q4(**patch):
        return fair.check_q4_trace(ref, [{**span, **patch}], t)[0]

    expect(q4() is True, 'Q4: the same span passes')
    expect(q4(inputTokens='1', startedAt='1700000000000') is True, 'Q4: a driver string of digits is an integer on purpose')
    expect(q4(inputTokens=decimal.Decimal(1)) is True, 'Q4: a Decimal with an integer value passes')
    expect(q4(inputTokens=True) is False, 'Q4: True is not the integer 1')
    expect(q4(outputTokens='') is False, 'Q4: an empty string is not the integer 0')
    expect(q4(outputTokens=False) is False, 'Q4: False is not the integer 0')
    expect(q4(inputTokens=1.9) is False, 'Q4: 1.9 is not 1')
    expect(q4(inputTokens=decimal.Decimal('1.9')) is False, 'Q4: Decimal 1.9 is not 1')
    expect(q4(inputTokens='1.0') is False, 'Q4: the string 1.0 is not an integer string')
    expect(q4(inputTokens=' 1') is False, 'Q4: a string with a space is not an integer string')
    expect(q4(inputTokens=float('nan')) is False, 'Q4: NaN is not a number of the data')
    expect(q4(endedAt=float('inf')) is False, 'Q4: inf is not a number of the data')
    expect(q4(input='hello wored') is False, 'Q4: a changed letter of the same length fails')
    expect(q4(model='') is False, 'Q4: an empty string is not None')

with tempfile.TemporaryDirectory() as d:
    open(os.path.join(d, 'truth.json'), 'w').write(json.dumps({'q4_traces': []}))
    open(os.path.join(d, 'q4-ref.ndjson'), 'w').write('')
    try:
        fair.load_q4_ref(d)
        threw = False
    except Exception:
        threw = True
    expect(threw, 'load_q4_ref: an empty truth.q4_traces is refused')

qs = fair.run_queries({k: (lambda: lambda: (True, '')) for k in fair.QUERY_IDS if k != 'Q5'}, unsupported={'Q6': 'declared'}, runs=2)
expect(qs['Q5']['status'] == 'fail' and qs['Q6']['status'] == 'unsupported' and qs['Q1']['status'] == 'ok', 'run_queries: missing = fail, declared = unsupported')

def boom():
    raise ValueError('could not parse "PRIVTEXT my prompt"')


qs = fair.run_queries({**{k: (lambda: lambda: (True, '')) for k in fair.QUERY_IDS}, 'Q2': boom}, runs=1)
expect(qs['Q2']['status'] == 'fail' and 'PRIVTEXT' not in json.dumps(qs) and 'sha256=' in qs['Q2']['note'], f"run_queries: an error note has no raw text (got {qs['Q2']['note']})")

print(f'{failed} FAILED' if failed else 'all passed')
sys.exit(1 if failed else 0)
