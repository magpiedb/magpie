# chDB (ClickHouse as an in-process library), one MergeTree table on disk, one row per span.
# usage: .venv/bin/python run.py ingest|query <profile> [variant]
# variant: 'textindex' plus any of the suffixes '-zstd3', '-fsync', '-frozen' in this order (e.g. textindex-fsync).
# Rules of bench/fair.mjs, copied: result file in $RESULTS or results/, strong Q4 check, durability / caches / disk fields, exit 1 on a wrong answer.
import importlib.metadata
import json
import os
import statistics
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
store = os.path.join(HERE, '.data', f'{profile}-{variant}')
ingest_file = store + '.ingest.json'
truth = json.load(open(os.path.join(data_dir, 'truth.json')))
RARE, COMMON, PHRASE = truth['needles']['RARE'], truth['needles']['COMMON'], truth['needles']['PHRASE']
AGG_FROM, Q5_USER, Q7_MODEL = truth['params']['AGG_FROM'], truth['params']['Q5_USER'], truth['params']['Q7_MODEL']


def result_file(name):
    d = os.environ.get('RESULTS') or os.path.join(ROOT, 'results')
    os.makedirs(d, exist_ok=True)
    return os.path.join(d, name)


def path_bytes(p):  # file lengths, as pathBytes in bench/fair.mjs, but a symlink counts 0: chDB links data/<db> to store/<uuid>
    if os.path.islink(p) or not os.path.exists(p):
        return 0
    if not os.path.isdir(p):
        return os.path.getsize(p)
    return sum(path_bytes(os.path.join(p, f)) for f in os.listdir(p))


# Q4 strong check, as checkQ4Trace in bench/fair.mjs: the length of the compact JSON of the 14 fields + 1 per span.
# UTF-8 bytes of JSON.stringify's text (non-ASCII kept as is, U+2028/U+2029 as \u escapes), as bench/real/convert.mjs counts its truth.
FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
          'inputTokens', 'outputTokens', 'error', 'input', 'output']
NUM = {'startedAt', 'endedAt', 'inputTokens', 'outputTokens'}


def span_line_bytes(s):
    o = {f: (int(s[f]) if f in NUM and s.get(f) is not None else s.get(f)) for f in FIELDS}
    line = json.dumps(o, separators=(',', ':'), ensure_ascii=False).replace('\u2028', '\\u2028').replace('\u2029', '\\u2029')
    return len(line.encode('utf-8', 'surrogatepass')) + 1


def check_q4_trace(rows, t):
    if len(rows) != t['spans']:
        return False, f"trace {t['traceId']}: {len(rows)} spans, truth {t['spans']}"
    if any(s['traceId'] != t['traceId'] for s in rows):
        return False, f"trace {t['traceId']}: a span of another trace"
    b = sum(span_line_bytes(s) for s in rows)
    if b != t['bytes']:
        return False, f"trace {t['traceId']}: spans as JSON are {b} bytes, truth {t['bytes']} (a field came back changed)"
    return True, ''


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
    import shutil
    shutil.rmtree(store, ignore_errors=True)
    os.makedirs(os.path.dirname(store), exist_ok=True)
    s = session.Session(store)
    s.query('CREATE DATABASE b')
    s.query(DDL)
    t0 = time.perf_counter()
    s.query(INSERT)
    if FROZEN:
        s.query('OPTIMIZE TABLE b.spans FINAL')
    seconds = time.perf_counter() - t0
    rows = int(s.query('SELECT count() FROM b.spans', 'CSV').bytes())
    if rows != truth['spans']:
        sys.exit(f'row count {rows} != {truth["spans"]}')
    parts = s.query("SELECT count(), sum(bytes_on_disk), sum(rows) FROM system.parts WHERE active AND database = 'b' AND table = 'spans'", 'ArrowTable').to_pylist()[0]
    syncs = int(s.query("SELECT value FROM system.events WHERE event = 'FileSync'", 'CSV').bytes() or 0)
    s.close()
    out = {'seconds': seconds, 'live': int(parts['sum(bytes_on_disk)']), 'store': path_bytes(store), 'parts': int(parts['count()']), 'file_syncs': syncs}
    json.dump(out, open(ingest_file, 'w'))
    print(json.dumps({'variant': variant, 'profile': profile, **out}))
    sys.exit(0)

s = session.Session(store)
s.query('SET use_query_cache = 0')
s.query('SET use_query_condition_cache = 0')
eff = s.query("SELECT getSetting('use_query_cache') qc, getSetting('use_query_condition_cache') qcc", 'ArrowTable').to_pylist()[0]
if eff['qc'] or eff['qcc']:
    sys.exit(f'caches still on: {eff}')
VERSION = s.query('SELECT version() v', 'ArrowTable').to_pylist()[0]['v']


def rows(sql):
    return s.query(sql, 'ArrowTable').to_pylist()


def word(w):
    return f'(hasToken(input, {lit(w)}) OR hasToken(output, {lit(w)}))'


def ms_since(t0):
    return (time.perf_counter() - t0) * 1000


def q1():
    n = rows(f'SELECT count() c FROM b.spans WHERE {word(RARE)}')[0]['c']
    return n == truth['q1_rare_spans'], f"count={n} want {truth['q1_rare_spans']}"


def q2():
    r = [x['spanId'] for x in rows(f'SELECT spanId FROM b.spans WHERE {word(COMMON)} ORDER BY startedAt DESC, spanId ASC LIMIT 50')]
    return r == truth['q2_newest50'], f'rows={len(r)}'


def q3():
    n = rows(f'SELECT count() c FROM b.spans WHERE (hasPhrase(input, {lit(PHRASE)}) OR hasPhrase(output, {lit(PHRASE)}))')[0]['c']
    return n == truth['q3_phrase_spans'], f"count={n} want {truth['q3_phrase_spans']}"


def q4():
    times, got, chars = [], [], 0
    for t in truth['q4_traces']:
        t0 = time.perf_counter()
        r = rows(f"SELECT {', '.join(FIELDS)} FROM b.spans WHERE traceId = {lit(t['traceId'])}")
        chars += sum(len(x['input']) + len(x['output']) for x in r)
        times.append(ms_since(t0))
        got.append(r)
    bad = next((c for c in (check_q4_trace(g, t) for g, t in zip(got, truth['q4_traces'])) if not c[0]), None)
    times.sort()
    note = bad[1] if bad else f"median ms over {len(times)} traces, all 14 fields; every span checked (14 fields as JSON = truth bytes, outside the timed part); payload_chars={chars}"
    return not bad, note, times[len(times) >> 1]


def q5():
    r = [x['traceId'] for x in rows(f"SELECT traceId FROM b.spans WHERE spanType = 'agent_run' AND userId = {lit(Q5_USER)} ORDER BY startedAt DESC, traceId ASC LIMIT 50")]
    return r == truth['q5_newest50'], f'rows={len(r)}'


def q6():
    got = {x['model']: x['t'] for x in rows(f"SELECT model, sum(inputTokens + outputTokens) t FROM b.spans WHERE spanType = 'model_generation' AND startedAt >= {int(AGG_FROM)} GROUP BY model")}
    return got == truth['q6_tokens_by_model'], f'groups={len(got)}; GROUP BY in the engine'


def q7():
    r = rows(f"""SELECT traceId, count() OVER () total FROM b.spans
      WHERE spanType = 'agent_run' AND traceId IN (SELECT traceId FROM b.spans GROUP BY traceId
        HAVING countIf(spanType = 'tool_call' AND error IS NOT NULL) > 0 AND countIf(spanType = 'model_generation' AND model = {lit(Q7_MODEL)}) > 0)
      ORDER BY startedAt DESC, traceId ASC LIMIT 50""")
    n = r[0]['total'] if r else 0
    return n == truth['q7_traces'] and [x['traceId'] for x in r] == truth['q7_newest50'], f"one query (GROUP BY traceId HAVING, count() OVER ()); count={n} want {truth['q7_traces']}"


def q8():
    n = rows(f"SELECT count() c FROM b.spans WHERE spanType = 'tool_call' AND startedAt >= {int(AGG_FROM)} AND {word(COMMON)}")[0]['c']
    return n == truth['q8_spans'], f"count={n} want {truth['q8_spans']}"


queries, wrong = {}, False
for qid, fn in [('Q1', q1), ('Q2', q2), ('Q3', q3), ('Q4', q4), ('Q5', q5), ('Q6', q6), ('Q7', q7), ('Q8', q8)]:
    runs, ok, note = [], True, ''
    for _ in range(8):
        t0 = time.perf_counter()
        try:
            res = fn()
        except Exception as e:  # a failed query stays in the output
            res = (False, f'error: {str(e)[:300]}')
        runs.append(res[2] if len(res) > 2 else ms_since(t0))  # Q4 reports its own per-trace median
        if not res[0]:
            ok, note = False, res[1]
        elif ok:
            note = res[1]
    note += '. cold = 1st run in a new process, OS cache may be warm'
    wrong |= not ok
    queries[qid] = {'ok': ok, 'cold_ms': round(runs[0], 2), 'warm_ms': [round(x, 2) for x in runs[1:]],
                    'median_warm_ms': round(statistics.median(runs[1:]), 2), 'note': note}
    print(qid, 'ok ' if ok else 'FAIL', note)
s.close()

ing = json.load(open(ingest_file))
out = result_file(f'chdb-{variant}-{profile}.json')
json.dump({
    'engine': 'chdb', 'variant': variant, 'profile': profile, 'version': VERSION, 'settings': SETTINGS,
    'ingest_seconds': ing['seconds'], 'ingest_spans_per_sec': round(truth['spans'] / ing['seconds']),
    'disk_bytes': ing['live'], 'raw_bytes': truth['bytes'],
    'durability': 'disk-synced' if FSYNC else 'OS-buffered',
    'durability_note': (
        f'fsync_after_insert=1 and fsync_part_directory=1 [{DOC_MT}]: the insert returns after the part files and the part directory are synced '
        f'(system.events FileSync after the load: {ing["file_syncs"]}). On macOS ClickHouse calls fsync(2), not F_FULLFSYNC '
        '(src/IO/WriteBufferFromFileDescriptor.cpp at v26.11.1.2942-stable, OS_DARWIN branch): the data reaches the drive, but its write cache is not flushed. '
        'Magpie uses F_FULLFSYNC, a stronger and slower sync.'
        if FSYNC else
        f'Defaults fsync_after_insert=0, fsync_part_directory=0 [{DOC_MT}]: the insert returns when the part is written to the OS and renamed into place, '
        'no fsync: an acknowledged insert survives a crash of the process, not of the machine. The -fsync variant syncs.'),
    'caches_off': 'SET use_query_cache=0 (https://clickhouse.com/docs/concepts/features/performance/caches/query-cache) and use_query_condition_cache=0 '
                  '(https://clickhouse.com/docs/reference/settings/session-settings#use_query_condition_cache), both checked with getSetting() in the session. '
                  'Mark, primary-index and text-index header/tokens/postings caches stay on (warm runs, like page caches).',
    'disk_live_bytes': ing['live'], 'disk_store_bytes': ing['store'],
    'disk_note': 'live = sum(bytes_on_disk) of the active parts of b.spans in system.parts after the load (columns, marks, primary index, both text indexes). '
                 'store = file lengths of the whole chDB path (plus inactive parts not yet removed, metadata, system logs), after the load and the close of the session. '
                 'disk_bytes = live (as bench/clickhouse).',
    'parts': ing['parts'], 'queries': queries,
}, open(out, 'w'), indent=1)
print('wrote', out)
sys.exit(1 if wrong else 0)
