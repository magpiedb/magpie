# chDB (ClickHouse as an in-process library), one MergeTree table on disk, one row per span.
# usage: .venv/bin/python run.py ingest|query <profile> [variant]
# variant: 'textindex' plus any of the suffixes '-zstd3', '-fsync', '-frozen' in this order (e.g. textindex-fsync).
# Rules of bench/fair.mjs, copied: result file in $RESULTS or results/, strong Q4 check, durability / caches / disk fields, exit 1 on a wrong answer.
import importlib.metadata
import json
import os
import sys
import time

from chdb import session

mode, profile = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else 'dev'
variant = sys.argv[3] if len(sys.argv) > 3 else 'textindex'
VARIANTS = {'textindex' + a + b + c for a in ('', '-zstd3') for b in ('', '-fsync') for c in ('', '-frozen')}
if variant not in VARIANTS:
    sys.exit(f'unknown variant {variant}: one of {sorted(VARIANTS)}')
ZSTD = 3 if '-zstd3' in variant else 1
FSYNC = '-fsync' in variant
FROZEN = '-frozen' in variant

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
data_dir = os.path.join(ROOT, 'data', profile)
ndjson = os.path.join(data_dir, 'spans.ndjson')
# The chDB path: <run root>/store, the run root made by run.sh (bench/lane.sh fair_root_start); the state file is next
# to the store, in the run root.
root, store = os.environ.get('FAIR_RUN_ROOT'), os.environ.get('FAIR_STORE')
if not root or store != os.path.join(root, 'store') or os.path.realpath(os.path.dirname(root)) != os.path.realpath(os.path.join(HERE, '.data')):
    sys.exit('FAIR_RUN_ROOT / FAIR_STORE are not a run root of bench/chdb: run bench/chdb/run.sh')
ingest_file = store + '.ingest.json'
truth = json.load(open(os.path.join(data_dir, 'truth.json')))
RARE, COMMON, PHRASE = truth['needles']['RARE'], truth['needles']['COMMON'], truth['needles']['PHRASE']
AGG_FROM, Q5_USER, Q7_MODEL = truth['params']['AGG_FROM'], truth['params']['Q5_USER'], truth['params']['Q7_MODEL']


def result_file(name):
    d = os.environ.get('RESULTS') or os.path.join(ROOT, 'results')
    os.makedirs(d, exist_ok=True)
    return os.path.join(d, name)


# Q4 strong check, value by value: bench/fair.py (the rule of checkQ4Trace in bench/fair.mjs).
sys.path.insert(0, os.path.dirname(HERE))
import fair  # noqa: E402
Q4_REF = fair.load_q4_ref(data_dir) if mode == 'query' else None


def check_q4_trace(rows, t):
    return fair.check_q4_trace(Q4_REF, rows, t)


def lit(s):
    return "'" + s.replace('\\', '\\\\').replace("'", "\\'") + "'"


DOC_TEXT = 'https://clickhouse.com/docs/reference/engines/table-engines/mergetree-family/textindexes'
DOC_MT = 'https://clickhouse.com/docs/reference/settings/merge-tree-settings'
# Text index per column (a phrase cannot cross fields): splitByNonAlpha (ASCII non-alphanumerics split), lower() preprocessor
# (truth words are lowercase; the needle of hasToken/hasPhrase gets the same preprocessor), positions for hasPhrase
# (support_phrase_search = 1, experimental, needs the MergeTree setting allow_experimental_text_index_phrase_search) [DOC_TEXT].
# Other index knobs at their defaults (dictionary_block_size 8192, posting_list_codec pfor, ...): their best values here are not measured.
TEXT = 'TYPE text(tokenizer = splitByNonAlpha, preprocessor = lower({c}), support_phrase_search = 1)'
TABLE_SETTINGS = 'allow_experimental_text_index_phrase_search = 1' + (', fsync_after_insert = 1, fsync_part_directory = 1' if FSYNC else '')
DDL = f"""CREATE TABLE b.spans (
  traceId String, userId String, spanId String, parentSpanId Nullable(String), name String,
  spanType LowCardinality(String), model LowCardinality(Nullable(String)),
  startedAt Int64, endedAt Int64, inputTokens Int64, outputTokens Int64, error Nullable(String),
  input String CODEC(ZSTD({ZSTD})), output String CODEC(ZSTD({ZSTD})),
  INDEX idx_input input {TEXT.format(c='input')},
  INDEX idx_output output {TEXT.format(c='output')}
) ENGINE = MergeTree ORDER BY (traceId, startedAt, spanId)
SETTINGS {TABLE_SETTINGS}"""
# One INSERT ... SELECT FROM file(): the engine reads and parses the ndjson itself (charged in the load time).
# max_insert_block_size_bytes = 268402944 (default 0 = rows only, 1M rows of 50 KB spans would be 50 GB in memory); same value
# as bench/clickhouse, equal to the default min_insert_block_size_bytes. A memory guard, not a speed setting.
INGEST_SETTINGS = 'max_insert_block_size_bytes = 268402944'
INSERT = f"""INSERT INTO b.spans SELECT * FROM file({lit(ndjson)}, JSONEachRow,
  'traceId String, userId String, spanId String, parentSpanId Nullable(String), name String, spanType String, model Nullable(String),
   startedAt Int64, endedAt Int64, inputTokens Int64, outputTokens Int64, error Nullable(String), input String, output String')
SETTINGS {INGEST_SETTINGS}"""

CORE = importlib.metadata.version('chdb-core')
WRAPPER = importlib.metadata.version('chdb')
SETTINGS = ' '.join([
    f'chdb {WRAPPER} (Python, in process) with chdb-core {CORE}; one Session on a disk path, MergeTree table b.spans, typed columns: '
    'LowCardinality spanType/model, Int64 times and tokens, Nullable parentSpanId/model/error, raw input/output text (not JSON-quoted).',
    f'input/output CODEC(ZSTD({ZSTD})): ClickHouse docs: ZSTD gives the best rates, levels above 3 rarely pay '
    '(https://clickhouse.com/docs/guides/clickhouse/data-modelling/compression/compression-in-clickhouse); other columns default codec.',
    'ORDER BY (traceId, startedAt, spanId): one trace is one range (Q4).',
    f'Text index per column {TEXT.format(c="<col>")} with MergeTree setting allow_experimental_text_index_phrase_search=1 (positions, experimental on-disk format) [{DOC_TEXT}].',
    'Word = hasToken(input, W) OR hasToken(output, W); phrase = hasPhrase(input, P) OR hasPhrase(output, P) (exact direct read from the positional index).',
    f'Load: one INSERT ... SELECT FROM file(ndjson, JSONEachRow, typed structure) SETTINGS {INGEST_SETTINGS} (memory guard for 50 KB spans).',
    'frozen: OPTIMIZE TABLE FINAL after the insert, inside the load time (one part; the docs warn against it as a routine step: '
    'https://clickhouse.com/docs/concepts/best-practices/avoid-optimize-final).' if FROZEN else
    'Not frozen: no OPTIMIZE FINAL; queries see the parts as the insert and background merges left them.',
    f'fsync: MergeTree settings fsync_after_insert=1, fsync_part_directory=1 [{DOC_MT}].' if FSYNC else
    'fsync_after_insert=0, fsync_part_directory=0 (defaults).',
    'Queries: SET use_query_cache=0, use_query_condition_cache=0 in the session (checked with getSetting). Results decoded in the client as ArrowTable -> Python rows.',
])

if mode == 'ingest':
    s = session.Session(store)  # the run root's own, empty store
    s.query('CREATE DATABASE b')
    s.query(DDL)

    def merges():
        return int(s.query("SELECT count() FROM system.merges WHERE database = 'b' AND table = 'spans'", 'CSV').bytes())
    t0 = time.perf_counter()
    s.query(INSERT)
    if FROZEN:
        s.query('OPTIMIZE TABLE b.spans FINAL')
    # Readiness (review RB4): the background merges the load started end inside the load time, so the store that is
    # measured and queried is the one the load leaves. At most 30 min, then the step fails.
    while merges():
        if time.perf_counter() - t0 > 1800:
            sys.exit('merges still running 30 min after the load')
        time.sleep(0.2)
    seconds = time.perf_counter() - t0
    rows = int(s.query('SELECT count() FROM b.spans', 'CSV').bytes())
    if rows != truth['spans']:
        sys.exit(f'row count {rows} != {truth["spans"]}')
    syncs = int(s.query("SELECT value FROM system.events WHERE event = 'FileSync'", 'CSV').bytes() or 0)

    parts = s.query("SELECT count() n, sum(bytes_on_disk) b FROM system.parts WHERE active AND database = 'b' AND table = 'spans'", 'ArrowTable').to_pylist()[0]
    # L (bench/fair.py mergetree_published): the table folder from the catalog (it does not move); `rest` reads the active
    # parts from it once this process (and the engine in it) has closed and exited, in the same walk as W and A.
    [table_dir] = s.query("SELECT data_paths FROM system.tables WHERE database = 'b' AND name = 'spans'", 'ArrowTable').to_pylist()[0]['data_paths']
    if not os.path.isdir(table_dir):
        sys.exit('system.tables.data_paths of b.spans is not a folder of the store')
    pub = fair.mergetree_published([table_dir])
    s.close()
    out = {'seconds': seconds, 'live': int(parts['b']), 'parts': int(parts['n']), 'file_syncs': syncs,
           'rest': {'engine': 'chdb', 'roots': [store], 'published': pub}, 'load_pid': os.getpid(), 'ingest_peak_rss_bytes': fair.peak_rss_bytes()}
    json.dump(out, open(ingest_file, 'w'))
    print(json.dumps({'variant': variant, 'profile': profile, 'seconds': seconds, 'parts': out['parts'], 'live': out['live']}))
    sys.exit(0)

s = session.Session(store)
s.query('SET use_query_cache = 0')
s.query('SET use_query_condition_cache = 0')
eff = s.query("SELECT toUInt8(getSetting('use_query_cache')) use_query_cache, toUInt8(getSetting('use_query_condition_cache')) use_query_condition_cache", 'ArrowTable').to_pylist()[0]
CACHES_CHECKED = fair.check_settings({'use_query_cache': 0, 'use_query_condition_cache': 0}, eff, 'chdb query session')
VERSION = s.query('SELECT version() v', 'ArrowTable').to_pylist()[0]['v']


def rows(sql):
    return s.query(sql, 'ArrowTable').to_pylist()


def word(w):
    return f'(hasToken(input, {lit(w)}) OR hasToken(output, {lit(w)}))'


def ms_since(t0):
    return (time.perf_counter() - t0) * 1000


# Each query builds its answer inside the timed part and returns its check (bench/fair.py run_queries).
def q1():
    n = rows(f'SELECT count() c FROM b.spans WHERE {word(RARE)}')[0]['c']
    return lambda: (n == truth['q1_rare_spans'], f"count={n} want {truth['q1_rare_spans']}")


def q2():
    r = [x['spanId'] for x in rows(f'SELECT spanId FROM b.spans WHERE {word(COMMON)} ORDER BY startedAt DESC, spanId ASC LIMIT 50')]
    return lambda: (r == truth['q2_newest50'], f'rows={len(r)}')


def q3():
    n = rows(f'SELECT count() c FROM b.spans WHERE (hasPhrase(input, {lit(PHRASE)}) OR hasPhrase(output, {lit(PHRASE)}))')[0]['c']
    return lambda: (n == truth['q3_phrase_spans'], f"count={n} want {truth['q3_phrase_spans']}")


def q4():
    times, got, chars = [], [], 0
    for t in truth['q4_traces']:
        t0 = time.perf_counter()
        r = rows(f"SELECT {', '.join(fair.FIELDS)} FROM b.spans WHERE traceId = {lit(t['traceId'])}")
        chars += sum(len(x['input']) + len(x['output']) for x in r)
        times.append(ms_since(t0))
        got.append(r)
    times.sort()

    def check():
        bad = next((c for c in (check_q4_trace(g, t) for g, t in zip(got, truth['q4_traces'])) if not c[0]), None)
        return not bad, bad[1] if bad else f"median ms over {len(times)} traces, all 14 fields; every span checked: all 14 values equal to its data line in q4-ref.ndjson, outside the timed part; payload_chars={chars}"
    return {'ms': times[len(times) >> 1], 'check': check}


def q5():
    r = [x['traceId'] for x in rows(f"SELECT traceId FROM b.spans WHERE spanType = 'agent_run' AND userId = {lit(Q5_USER)} ORDER BY startedAt DESC, traceId ASC LIMIT 50")]
    return lambda: (r == truth['q5_newest50'], f'rows={len(r)}')


def q6():
    r = rows(f"SELECT model, sum(inputTokens + outputTokens) t FROM b.spans WHERE spanType = 'model_generation' AND startedAt >= {int(AGG_FROM)} GROUP BY model")
    got = {x['model']: x['t'] for x in r}
    return lambda: (len(r) == len(got) and got == truth['q6_tokens_by_model'], f'groups={len(r)}; GROUP BY in the engine')


def q7():
    r = rows(f"""SELECT traceId, count() OVER () total FROM b.spans
      WHERE spanType = 'agent_run' AND traceId IN (SELECT traceId FROM b.spans GROUP BY traceId
        HAVING countIf(spanType = 'tool_call' AND error IS NOT NULL) > 0 AND countIf(spanType = 'model_generation' AND model = {lit(Q7_MODEL)}) > 0)
      ORDER BY startedAt DESC, traceId ASC LIMIT 50""")
    n = r[0]['total'] if r else 0
    got = [x['traceId'] for x in r]
    return lambda: (n == truth['q7_traces'] and got == truth['q7_newest50'], f"one query (GROUP BY traceId HAVING, count() OVER ()); count={n} want {truth['q7_traces']}")


def q8():
    n = rows(f"SELECT count() c FROM b.spans WHERE spanType = 'tool_call' AND startedAt >= {int(AGG_FROM)} AND {word(COMMON)}")[0]['c']
    return lambda: (n == truth['q8_spans'], f"count={n} want {truth['q8_spans']}")


queries = fair.run_queries({'Q1': q1, 'Q2': q2, 'Q3': q3, 'Q4': q4, 'Q5': q5, 'Q6': q6, 'Q7': q7, 'Q8': q8},
                           extra={q: {'note': 'cold = 1st run in a new process, OS cache may be warm'} for q in fair.QUERY_IDS})
wrong = any(not v['ok'] and v['status'] != 'unsupported' for v in queries.values())
after = fair.disk_snapshot('chdb', 'after-queries', {'bytes': None, 'reason': 'not measured after the queries'}, [store])
s.close()

ing = json.load(open(ingest_file))
out = result_file(f'chdb-{variant}-{profile}.json')
json.dump({
    'engine': 'chdb', 'variant': variant, 'profile': profile, 'version': VERSION, 'settings': SETTINGS,
    'ingest_seconds': ing['seconds'], 'ingest_spans_per_sec': round(truth['spans'] / ing['seconds']),
    'raw_bytes': truth['bytes'],
    'durability': 'disk-synced' if FSYNC else 'OS-buffered',
    'durability_note': (
        f'fsync_after_insert=1 and fsync_part_directory=1 [{DOC_MT}]: the insert returns after the part files and the part directory are synced '
        f'(system.events FileSync after the load: {ing["file_syncs"]}). '
        + ('On macOS ClickHouse calls fsync(2), not F_FULLFSYNC '
           '(src/IO/WriteBufferFromFileDescriptor.cpp at v26.11.1.2942-stable, OS_DARWIN branch): the data reaches the drive, but its write cache is not flushed. '
           'Magpie uses F_FULLFSYNC, a stronger and slower sync.'
           if sys.platform == 'darwin' else
           'On Linux ClickHouse calls fsync(2), the strongest sync call there (F_FULLFSYNC exists only on macOS); Magpie uses fdatasync and fsync there too.')
        if FSYNC else
        f'Defaults fsync_after_insert=0, fsync_part_directory=0 [{DOC_MT}]: the insert returns when the part is written to the OS and renamed into place, '
        'no fsync: an acknowledged insert survives a crash of the process, not of the machine. The -fsync variant syncs.'),
    'caches_off': 'SET use_query_cache=0 (https://clickhouse.com/docs/concepts/features/performance/caches/query-cache) and use_query_condition_cache=0 '
                  '(https://clickhouse.com/docs/reference/settings/session-settings#use_query_condition_cache), both checked with getSetting() in the session. '
                  'Mark, primary-index and text-index header/tokens/postings caches stay on (warm runs, like page caches).',
    'caches_checked': CACHES_CHECKED,
    **fair.disk_fields([ing['snap'], after], ing['live'], 'sum(bytes_on_disk) of the active parts of b.spans in system.parts after the load (as bench/clickhouse)'),
    **fair.runtime_fields(ing['ingest_peak_rss_bytes'], {'chdb': WRAPPER, 'chdb-core': CORE}),
    **fair.run_fields(),
    'parts': ing['parts'], 'queries': queries,
}, open(out, 'w'), indent=1)
print('wrote', out)
sys.exit(1 if wrong else 0)
