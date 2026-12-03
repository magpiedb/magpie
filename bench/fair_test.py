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


# check_settings: the query process stops before any timed query when a cache setting is not the one asked for.
def raises(f):
    try:
        f()
        return False
    except Exception:
        return True


expect(raises(lambda: fair.check_settings({'use_query_cache': 0}, {'use_query_cache': 1}, 't')), 'check_settings: a cache still on raises')
expect(raises(lambda: fair.check_settings({'use_query_cache': 0}, {}, 't')), 'check_settings: a setting not read back raises')
expect(fair.check_settings({'a': 0}, {'a': 0, 'b': 1}, 't') == {'a': 0}, 'check_settings: returns the values read back')

# The disk contract through the one implementation (bench/fair-disk.mjs CLI), as bench/chdb calls it.
with tempfile.TemporaryDirectory() as d:
    store = os.path.join(d, 'store')
    os.makedirs(os.path.join(store, 'store', 'abc'))
    os.makedirs(os.path.join(store, 'metadata'))
    open(os.path.join(store, 'store', 'abc', 'data.bin'), 'wb').write(b'x' * 5000)
    open(os.path.join(store, 'metadata', 'b.sql'), 'wb').write(b'x' * 70)
    os.link(os.path.join(store, 'store', 'abc', 'data.bin'), os.path.join(store, 'store', 'abc', 'hard.bin'))
    pub = {**fair.named_files([os.path.join(store, 'store', 'abc', 'data.bin'), os.path.join(store, 'store', 'abc', 'hard.bin')]), 'exact': True, 'method': 'test'}
    expect(pub['bytes'] == 5000 and pub['files'] == 1, 'named_files: each inode once')
    expect(raises(lambda: fair.named_files([os.path.join(store, 'gone.bin')])), 'named_files: a missing named file raises, never 0')
    snap = fair.disk_snapshot('chdb', 'after-load', pub, [store])
    expect(snap['complete'] and snap['folder_file_bytes']['bytes'] == 5070 and snap['folder_file_bytes']['by_kind']['metadata']['bytes'] == 70,
           f"disk_snapshot: W once per inode, metadata apart (got {snap['folder_file_bytes']})")
    after = fair.disk_snapshot('chdb', 'after-queries', {'bytes': None, 'reason': 'test'}, [store])
    f = fair.disk_fields([snap, after], 5000, 'what the old number counted')
    expect(f['disk_contract'] == 'fair-disk-2' and f['published_file_bytes'] == 5000 and f['disk_bytes_legacy'].startswith('LEGACY'), 'disk_fields: the three sizes and the labelled legacy number')
    expect(raises(lambda: fair.disk_fields([snap, after], 5000, '')), 'disk_fields: the legacy number needs its note')
    expect(raises(lambda: fair.disk_snapshot('chdb', 'after-load', pub, [os.path.join(d, 'gone')])), 'disk_snapshot: a missing root raises, never 0 bytes')

# B7: the chDB adapter (fair.active_parts_published) never reports exact bytes with files left out.
app = getattr(fair, 'active_parts_published', None)
expect(app is not None, 'B7: bench/fair.py has the strict active-parts adapter')
if app:
    with tempfile.TemporaryDirectory() as d:
        p1, p2 = os.path.join(d, 'all_1_1_0'), os.path.join(d, 'all_2_2_0')
        for p, n in ((p1, 3000), (p2, 2000)):
            os.makedirs(p)
            open(os.path.join(p, 'data.bin'), 'wb').write(b'x' * n)
        parts = [{'path': p1, 'bytes_on_disk': 3000}, {'path': p2, 'bytes_on_disk': 2000}]
        nosleep = lambda s: None
        good = app(lambda: {'parts': parts, 'merges': 0}, sleep=nosleep)
        expect(good['bytes'] == 5000 and good['exact'] is True, f'B7: stable active parts give their exact file bytes (got {good})')
        gone = app(lambda: {'parts': parts + [{'path': os.path.join(d, 'all_3_3_0'), 'bytes_on_disk': 10}], 'merges': 0}, sleep=nosleep)
        expect(gone['bytes'] is None and 'reason' in gone, 'B7: a missing active-part folder gives no number, never a smaller exact one')
        reads = iter(range(100))
        moving = app(lambda: {'parts': parts[:1 + next(reads) % 2], 'merges': 0}, sleep=nosleep)
        expect(moving['bytes'] is None, 'B7: active parts that change between the reads give no number')
        merging = app(lambda: {'parts': parts, 'merges': 1}, sleep=nosleep)
        expect(merging['bytes'] is None, 'B7: a merge that keeps running gives no number')
        short = app(lambda: {'parts': [{'path': p1, 'bytes_on_disk': 9999}], 'merges': 0}, sleep=nosleep)
        expect(short['bytes'] is None, 'B7: files that add up to less than bytes_on_disk give no number')
        sub = os.path.join(p2, 'sub')
        os.makedirs(sub)
        os.chmod(sub, 0)
        unreadable = app(lambda: {'parts': parts, 'merges': 0}, sleep=nosleep)
        os.chmod(sub, 0o755)
        expect(unreadable['bytes'] is None, 'B7: a folder of a part that cannot be read gives no number (os.walk errors are not skipped)')

# B4: a Python harness writes the run it belongs to.
os.environ['FAIR_RUN_ID'], os.environ['FAIR_CONFIG_SHA256'] = 'R', 'C'
rf = getattr(fair, 'run_fields', lambda: {})()
expect(rf.get('fair_run') == {'run_id': 'R', 'config_sha256': 'C'}, 'B4: run_fields gives the run id and config hash')

print(f'{failed} FAILED' if failed else 'all passed')
sys.exit(1 if failed else 0)
