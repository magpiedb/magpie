# Self-test of bench/fair.py, the rules of the Python harnesses (bench/chdb, bench/python); the same cases as
# bench/fair-test.mjs. No engine, no data set. usage: python3 -I bench/fair_test.py   (exit 1 when a rule is broken)
import decimal
import shutil
import subprocess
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
    after = fair.disk_snapshot('chdb', 'after-queries', pub, [store])
    expect(after['complete'] and after['folder_file_bytes']['bytes'] == 5070 and after['folder_file_bytes']['by_kind']['metadata']['bytes'] == 70,
           f"disk_snapshot: W once per inode, metadata apart (got {after['folder_file_bytes']})")
    # The at-rest snapshot exists only through `rest` (bench/fair-disk.mjs), as bench/chdb/run.sh makes it: a state file
    # whose load process has exited.
    state = os.path.join(d, 'state.json')
    dead = subprocess.run([sys.executable, '-c', 'import os; print(os.getpid())'], capture_output=True, text=True).stdout.strip()
    json.dump({'load_pid': int(dead), 'rest': {'engine': 'chdb', 'roots': [store], 'published': pub}}, open(state, 'w'))
    made = subprocess.run(['node', os.path.join(fair.ROOT, 'bench', 'fair-disk.mjs'), 'rest', state]).returncode == 0
    expect(made, '[new API] rest: the at-rest snapshot of a state file whose load process has exited')
    if made:
        snap = json.load(open(state))['snap']
        f = fair.disk_fields([snap, after], 5000, 'what the old number counted')
        expect(f['disk_contract'] == 'fair-disk-3' and f['disk_inventory']['snapshots'][0]['published_file_bytes']['bytes'] == 5000 and f['disk_bytes_legacy'].startswith('LEGACY'),
               '[new API] disk_fields: the at-rest snapshot first, the sizes in it, the labelled legacy number')
        expect(raises(lambda: fair.disk_fields([snap, after], 5000, '')), '[new API] disk_fields: the legacy number needs its note')
        expect(raises(lambda: fair.disk_fields([after, snap], 5000, 'n')), '[new API] disk_fields: a headline that is not at rest is refused')
    expect(raises(lambda: fair.disk_snapshot('chdb', 'after-queries', pub, [os.path.join(d, 'gone')])), 'disk_snapshot: a missing root raises, never 0 bytes')

# The chDB adapter, through the calls bench/chdb/run.py makes: active_parts_published(read_parts), then the disk snapshot
# (here 'after-queries', a phase both trees accept). CONTROL = passes on this tree and on 3d3475f; [red on 3d3475f] =
# fails there because of the defect it names.
app = getattr(fair, 'active_parts_published', None)
with tempfile.TemporaryDirectory() as d:
    root = os.path.join(d, 'store')
    p1, p2, p3 = (os.path.join(root, n) for n in ('all_1_1_0', 'all_2_2_0', 'all_1_2_1'))
    for p, n in ((p1, 3000), (p2, 2000)):
        os.makedirs(p)
        open(os.path.join(p, 'data.bin'), 'wb').write(b'x' * n)
    parts = [{'path': p1, 'bytes_on_disk': 3000}, {'path': p2, 'bytes_on_disk': 2000}]

    def L(pub):
        return fair.disk_snapshot('chdb', 'after-queries', pub, [root])['published_file_bytes']['bytes']
    expect(L(app(lambda: {'parts': parts, 'merges': 0})) == 5000, 'CONTROL B7: settled active parts give their exact file bytes')
    expect(L(app(lambda: {'parts': parts + [{'path': os.path.join(root, 'all_9_9_0'), 'bytes_on_disk': 10}], 'merges': 0})) is None,
           'CONTROL B7: a missing active-part folder gives no number, never a smaller exact one')
    expect(L(app(lambda: {'parts': [{'path': p1, 'bytes_on_disk': 9999}], 'merges': 0})) is None, 'CONTROL B7: files below the bytes_on_disk of the catalog give no number')
    expect(L(app(lambda: {'parts': parts, 'merges': 1})) is None, 'CONTROL B7: a merge that keeps running gives no number')
    # RB4: a merge between the catalog read and the snapshot: parts 1 and 2 become part 3 (the catalog follows). L must
    # not be the bytes of the parts that are gone.
    pub = app(lambda: {'parts': parts, 'merges': 0})
    os.makedirs(p3)
    open(os.path.join(p3, 'data.bin'), 'wb').write(b'x' * 4800)
    shutil.rmtree(p1)
    shutil.rmtree(p2)
    got = L(pub)
    expect(got is None or got == 4800, f'[red on 3d3475f] RB4: a part list read before a merge gives no L of the merged-away parts (got {got})')

# B4: a Python harness writes the run it belongs to.
os.environ['FAIR_RUN_ID'], os.environ['FAIR_CONFIG_SHA256'] = 'R', 'C'
rf = getattr(fair, 'run_fields', lambda: {})()
expect(rf.get('fair_run') == {'run_id': 'R', 'config_sha256': 'C'}, 'B4: run_fields gives the run id and config hash')

print(f'{failed} FAILED' if failed else 'all passed')
sys.exit(1 if failed else 0)
