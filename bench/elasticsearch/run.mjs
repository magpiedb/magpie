// Elasticsearch 9.x over HTTP (Node fetch). One index, _bulk load, refresh + force-merge to 1 segment.
// usage: node bench/elasticsearch/run.mjs ingest|query <profile> [variant=default]   (server started by run.sh)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { resultFile as fairResultFile, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, checkSettings, exitOnWrong } from '../fair.mjs';
import { snapshot, diskFields, variantPaths, restPlan } from '../fair-disk.mjs';

const [mode, profile = 'dev', variant = 'default'] = process.argv.slice(2);
if (!['default', 'best_compression'].includes(variant)) throw new Error(`unknown variant ${variant}`);
// best_compression: the two settings the "tune for disk usage" page names for this case (https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/disk-usage):
// index.codec=best_compression (https://www.elastic.co/docs/reference/elasticsearch/index-settings/index-modules) and norms off on the text fields,
// since no query here scores (https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/norms). Positions stay on (index_options default), so phrases work.
const SMALL = variant === 'best_compression';
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// The store root: run.sh mounts <store>/data at the data path and <store>/logs at the logs path of the image. The state
// and lane files are next to it, outside it.
const { store, state: stateFile, lane } = variantPaths(import.meta.dirname);
const resultFile = fairResultFile(`elasticsearch-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;
const BASE = 'http://127.0.0.1:19200';
const IDX = 'spans';

async function es(method, url, body, raw) {
  const r = await fetch(BASE + url, { method, headers: { 'content-type': raw ? 'application/x-ndjson' : 'application/json' },
    body: body === undefined ? undefined : raw ? body : JSON.stringify(body) });
  const j = await r.json();
  if (!r.ok) throw new Error(`${method} ${url}: ${JSON.stringify(j).slice(0, 300)}`);
  return j;
}

// The disk (bench/fair-disk.mjs contract). W by kind: the data path holds the node state (_state/, node.lock) and, per
// shard, the Lucene files (index/, with the commit point segments_N and write.lock as metadata), translog/ and _state/.
const MOUNTS = [['/usr/share/elasticsearch/data', path.join(store, 'data')], ['/usr/share/elasticsearch/logs', path.join(store, 'logs')]];
const RULES = [
  [/^logs\//, 'logs'],
  [/\/translog\//, 'wal'],
  [/(^|\/)(_state\/|(node|write)\.lock$|segments_[0-9a-z]+$)/, 'metadata'],
  [/^data\/indices\/[^/]+\/\d+\/index\//, 'data'],
  [/^data\/snapshot_cache\//, 'cache'],
];
// L = _stats primaries.store.size_in_bytes: an API figure of the shard store (exact: false). Whether it equals the file
// lengths of the files the last Lucene commit names is OPEN (it was not reconciled with IndexCommit.getFileNames()).
// L is read from the running server after the load; W and A are measured at rest by `rest` (run.sh stops the container).
const BOUNDARY_ES = 'the root holds the data path (data/) and the logs path (logs/) of the image. The server log goes to the console (docker logs), outside the root: the Docker image turns the file appenders of log4j2 into console ones ' +
  '(build-tools-internal/src/main/java/org/elasticsearch/gradle/internal/docker/TransformLog4jConfigFilter.java at v9.5.7). The GC log (jvm.options file=gc.log, "the same default location as the Elasticsearch logs": https://www.elastic.co/docs/reference/elasticsearch/jvm-settings) is in logs/. ' +
  'config/ (keystore, jvm.options.d) stays in the image layer, outside.';
const loadPlan = async () => {
  const p = (await es('GET', `/${IDX}/_stats/store,translog,segments,docs`))._all.primaries;
  const uuid = (await es('GET', `/${IDX}/_settings`))[IDX].settings.index.uuid;
  if (!fs.existsSync(path.join(store, 'data', 'indices', uuid))) throw new Error(`the index folder data/indices/${uuid} is not under the store root`);
  return restPlan({
    roots: [store], rules: RULES, linkMap: MOUNTS,
    published: {
      bytes: p.store.size_in_bytes, exact: false,
      method: '_stats primaries.store.size_in_bytes of the index (one shard, no replica): an API statistic of the shard store, not checked against the files of the last Lucene commit (OPEN) (https://www.elastic.co/docs/api/elasticsearch/operation/operation-indices-stats)',
      cross_check: { translog_bytes: p.translog.size_in_bytes, translog_uncommitted_bytes: p.translog.uncommitted_size_in_bytes, segments: p.segments.count, docs: p.docs.count,
        note: 'the translog is WAL (counted in W), never added to L' },
    },
    boundary: BOUNDARY_ES,
  });
};

if (mode === 'ingest') {
  const t0 = process.hrtime.bigint();
  await es('PUT', `/${IDX}`, {
    settings: { number_of_shards: 1, number_of_replicas: 0, refresh_interval: '-1', 'index.sort.field': 'startedAt', 'index.sort.order': 'desc',
      // No saved answers: shard request cache off (https://www.elastic.co/docs/reference/elasticsearch/rest-apis/shard-request-cache),
      // and the query (filter) cache off (https://www.elastic.co/docs/reference/elasticsearch/configuration-reference/node-query-cache-settings).
      'index.requests.cache.enable': false, 'index.queries.cache.enabled': false,
      // Default, set so the result file says it: fsync + commit of the translog before a bulk request is acknowledged (https://www.elastic.co/docs/reference/elasticsearch/index-settings/translog).
      'index.translog.durability': 'request',
      ...(SMALL && { 'index.codec': 'best_compression' }) },
    mappings: { dynamic: 'strict', properties: {
      traceId: { type: 'keyword' }, userId: { type: 'keyword' }, spanId: { type: 'keyword' }, parentSpanId: { type: 'keyword' },
      name: { type: 'keyword' }, spanType: { type: 'keyword' }, model: { type: 'keyword' }, error: { type: 'keyword' },
      startedAt: { type: 'long' }, endedAt: { type: 'long' }, inputTokens: { type: 'long' }, outputTokens: { type: 'long' },
      input: { type: 'text', ...(SMALL && { norms: false }) }, output: { type: 'text', ...(SMALL && { norms: false }) } } },
  });
  const rl = readline.createInterface({ input: fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  const ACTION = '{"index":{}}\n';
  const LIMIT = 16 << 20; // bytes per _bulk request (ES limit is 100 MB)
  let buf = [], size = 0, n = 0;
  const flush = async () => {
    if (!buf.length) return;
    const j = await es('POST', `/${IDX}/_bulk`, buf.join(''), true);
    if (j.errors) throw new Error('bulk errors: ' + JSON.stringify(j.items.find(i => i.index.error)).slice(0, 400));
    buf = []; size = 0;
  };
  for await (const line of rl) { // streamed: heavy is 4.8 GB
    if (!line) continue;
    n++;
    buf.push(ACTION, line, '\n');
    size += line.length * 1.1 + 15; // ascii data: chars ~ bytes
    if (size >= LIMIT) await flush();
  }
  await flush();
  await es('POST', `/${IDX}/_refresh`);
  await es('POST', `/${IDX}/_forcemerge?max_num_segments=1`);
  await es('POST', `/${IDX}/_flush`);
  await es('PUT', `/${IDX}/_settings`, { index: { refresh_interval: '1s' } }); // restore default
  const seconds = ms(t0) / 1000;
  // L after the readiness barrier (refresh, force merge, flush); W and A at rest, by `rest`.
  const rest = await loadPlan();
  const docs = rest.published.cross_check.docs;
  if (n !== truth.spans || docs !== n) throw new Error(`loaded ${n}, es has ${docs}, truth ${truth.spans}`);
  const set = (await es('GET', `/${IDX}/_settings?include_defaults=true&flat_settings=true`))[IDX];
  const eff = k => set.settings[k] ?? set.defaults[k];
  const effective = Object.fromEntries(['index.codec', 'index.translog.durability', 'index.queries.cache.enabled', 'index.requests.cache.enable'].map(k => [k, eff(k)]));
  // disk = the old disk_bytes: _stats primaries.store.size_in_bytes after the merge and flush, the same call as L.
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk: rest.published.bytes, effective, rest, load_pid: process.pid }));
  console.log(JSON.stringify({ engine: 'elasticsearch', variant, profile, ingest_seconds: +seconds.toFixed(2), published_GB: +(rest.published.bytes / 1e9).toFixed(3) }));
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// request_cache=false on every request too (https://www.elastic.co/docs/reference/elasticsearch/rest-apis/shard-request-cache).
// track_total_hits:false unless a query needs the total: Q2/Q5 need only the top 50 (SPEC), an exact total is extra work.
const search = (body) => es('POST', `/${IDX}/_search?request_cache=false`, { track_total_hits: false, ...body });
const count = async query => (await es('POST', `/${IDX}/_count`, { query })).count;
const word = w => ({ bool: { should: [{ match: { input: w } }, { match: { output: w } }], minimum_should_match: 1 } });
const phrase = p => ({ bool: { should: [{ match_phrase: { input: p } }, { match_phrase: { output: p } }], minimum_should_match: 1 } });
const SORT = [{ startedAt: 'desc' }, { spanId: 'asc' }];

// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: async () => { const n = await count(word(RARE)); return () => [n === truth.q1_rare_spans, `count=${n}`]; },
  Q2: async () => {
    const r = await search({ query: word(COMMON), sort: SORT, size: 50, _source: false, fields: ['spanId'] });
    const ids = r.hits.hits.map(h => h.fields.spanId[0]);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: async () => { const n = await count(phrase(PHRASE)); return () => [n === truth.q3_phrase_spans, `count=${n}`]; },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await search({ query: { term: { traceId: t.traceId } }, size: 10000, track_total_hits: true }); // _source holds full input+output
      // A trace larger than the result window (10000, index.max_result_window) would come back cut: a FAIL, never a short answer.
      if (r.hits.total.relation !== 'eq' || r.hits.total.value !== r.hits.hits.length) throw new Error(`trace ${t.traceId}: ${r.hits.hits.length} hits of ${r.hits.total.value} (${r.hits.total.relation}): the result window cut it`);
      const spans = r.hits.hits.map(h => h._source);
      for (const x of spans) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push([spans, t]);
    }
    times.sort((a, b) => a - b);
    return { ms: times[times.length >> 1], check: () => {
      let ok = true, why = '';
      for (const [spans, t] of got) { // outside the timed part: every span with all 14 fields, as sent
        const [good, w] = checkQ4Trace(spans, t);
        if (!good && ok) why = w;
        ok &&= good;
      }
      return [ok, `payload_chars=${bytes}${why && ' ' + why}`];
    } };
  },
  Q5: async () => {
    const r = await search({ query: { bool: { filter: [{ term: { spanType: 'agent_run' } }, { term: { userId: Q5_USER } }] } },
      sort: [{ startedAt: 'desc' }, { traceId: 'asc' }], size: 50, _source: false, fields: ['traceId'] });
    const ids = r.hits.hits.map(h => h.fields.traceId[0]);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: async () => {
    const r = await search({ size: 0, track_total_hits: false,
      query: { bool: { filter: [{ term: { spanType: 'model_generation' } }, { range: { startedAt: { gte: AGG_FROM } } }] } },
      aggs: { m: { terms: { field: 'model', size: 1000 }, aggs: { i: { sum: { field: 'inputTokens' } }, o: { sum: { field: 'outputTokens' } } } } } });
    // terms keeps the 1000 largest models: more would be cut (sum_other_doc_count > 0), a FAIL, never a short answer.
    if (r.aggregations.m.sum_other_doc_count) throw new Error(`terms aggregation cut: sum_other_doc_count=${r.aggregations.m.sum_other_doc_count}`);
    const buckets = r.aggregations.m.buckets;
    const got = Object.fromEntries(buckets.map(b => [b.key, b.i.value + b.o.value]));
    return () => [sameSums(got, buckets.length, truth.q6_tokens_by_model), `groups=${buckets.length}`];
  },
  Q7: async () => {
    // Step 1: composite agg over traceId, paged with after_key until the end (exhaustive), on spans of either kind, with two filter
    // sub-aggs (span counts per kind). Pipeline aggs (bucket_selector) are not supported under composite
    // (https://www.elastic.co/docs/reference/aggregations/search-aggregations-bucket-composite-aggregation), so the client keeps the
    // buckets where both counts are > 0: client_side.
    const hit = [];
    let after;
    do {
      const r = await search({ size: 0,
        query: { bool: { should: [
          { bool: { filter: [{ term: { spanType: 'tool_call' } }, { exists: { field: 'error' } }] } },
          { bool: { filter: [{ term: { spanType: 'model_generation' } }, { term: { model: Q7_MODEL } }] } }], minimum_should_match: 1 } },
        aggs: { t: { composite: { size: 10000, sources: [{ id: { terms: { field: 'traceId' } } }], ...(after && { after }) },
          aggs: { err: { filter: { term: { spanType: 'tool_call' } } }, mod: { filter: { term: { spanType: 'model_generation' } } } } } } });
      for (const b of r.aggregations.t.buckets) if (b.err.doc_count > 0 && b.mod.doc_count > 0) hit.push(b.key.id);
      after = r.aggregations.t.buckets.length ? r.aggregations.t.after_key : undefined;
    } while (after);
    // Step 2: roots of those traces, newest first (chunked terms query, client-side merge of per-chunk top 50).
    const top = [];
    for (let i = 0; i < hit.length; i += 10000) {
      const r = await search({ query: { bool: { filter: [{ term: { spanType: 'agent_run' } }, { terms: { traceId: hit.slice(i, i + 10000) } }] } },
        sort: [{ startedAt: 'desc' }, { traceId: 'asc' }], size: 50, _source: false, fields: ['traceId', 'startedAt'] });
      for (const h of r.hits.hits) top.push([h.fields.startedAt[0], h.fields.traceId[0]]);
    }
    top.sort((a, b) => b[0] - a[0] || (a[1] < b[1] ? -1 : 1));
    const ids = top.slice(0, 50).map(x => x[1]);
    return () => [hit.length === truth.q7_traces && same(ids, truth.q7_newest50), `count=${hit.length}`];
  },
  Q8: async () => {
    const n = await count({ bool: { filter: [word(COMMON), { term: { spanType: 'tool_call' } }, { range: { startedAt: { gte: AGG_FROM } } }] } });
    return () => [n === truth.q8_spans, `count=${n}`];
  },
};

// Caches, read back in the query process before the first timed query (bench/fair.mjs checkSettings: a mismatch stops the
// run). The hit counters of both caches are read before and after the queries: a hit means a cached answer, and stops the run.
const flat = (await es('GET', `/${IDX}/_settings?flat_settings=true&include_defaults=true`))[IDX];
const cacheSettings = checkSettings({ 'index.requests.cache.enable': 'false', 'index.queries.cache.enabled': 'false' }, { ...flat.defaults, ...flat.settings }, 'elasticsearch index settings');
const cacheCounters = async () => {
  const p = (await es('GET', `/${IDX}/_stats/request_cache,query_cache`))._all.primaries;
  return { request_cache_hits: p.request_cache.hit_count, request_cache_misses: p.request_cache.miss_count, query_cache_hits: p.query_cache.hit_count, query_cache_misses: p.query_cache.miss_count };
};
const countersBefore = await cacheCounters();
const queries = await runQueries(Q, {
  extra: { Q7: { client_side: true, note: 'client_side: the harness keeps the composite buckets (traceId) where both filter counts are > 0, and merges the top 50 of the root-span searches' } },
});
const countersAfter = await cacheCounters();
if (countersAfter.request_cache_hits !== countersBefore.request_cache_hits || countersAfter.query_cache_hits !== countersBefore.query_cache_hits)
  throw new Error(`a cache answered during the timed queries: before ${JSON.stringify(countersBefore)}, after ${JSON.stringify(countersAfter)}`);
const caches_checked = { index_settings: cacheSettings, request_cache_param: 'request_cache=false on every _search', counters_before_queries: countersBefore, counters_after_queries: countersAfter };
const afterQueries = snapshot({ phase: 'after-queries', roots: [store], rules: RULES, linkMap: MOUNTS, published: { bytes: null, reason: 'not measured after the queries' }, boundary: BOUNDARY_ES });
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const info = await es('GET', '/');
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'elasticsearch', variant, profile, version: info.version.number,
  settings: `Docker ${process.env.IMAGE}, new container per run in the server lane of bench/lane.sh (SERVER_MEM=${process.env.SERVER_MEM}, SERVER_CPUS=${process.env.SERVER_CPUS}, swap off; the limits Docker applied and the image digest are in runtime.container), single node, ` +
    'data and logs bind-mounted from a fresh run root bench/elasticsearch/.data/run-XXXXXXXX/store (bench/lane.sh)/{data,logs}. ' +
    `Non-default: xpack.security.enabled=false (no auth overhead, local only); discovery.type=single-node; ES_JAVA_OPTS -Xms/-Xmx = ${process.env.HEAP} (half the lane memory, rest for Lucene OS file cache: https://www.elastic.co/docs/reference/elasticsearch/jvm-settings); ` +
    'cluster.routing.allocation.disk.threshold_enabled=false (Docker disk may be near full watermarks, would block shard allocation). ' +
    'Index: 1 shard, 0 replicas (single node), refresh_interval=-1 during load then restored to 1s, index sort startedAt desc (Q2/Q5/Q7 sort by startedAt desc: early termination on the sorted segment; costs some ingest time). ' +
    `Effective index settings (read after the load): ${JSON.stringify(ing.effective ?? {})}. ` +
    'Mapping dynamic:strict; ids/spanType/model/userId/name/error = keyword (error: exists query = IS NOT NULL), times/tokens = long, input/output = text (standard analyzer, index_options default = positions, so phrases work). ' +
    (SMALL ? 'Variant best_compression: index.codec=best_compression (ZSTD; https://www.elastic.co/docs/reference/elasticsearch/index-settings/index-modules) and norms:false on input/output (no query here scores; https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/norms), as the disk-usage page advises (https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/disk-usage). '
      : 'Variant default: default codec (LZ4) and norms on (Elasticsearch defaults). ') +
    '_source stored (default): Q4 reads full input+output from it; it is the only way to return the text. ' +
    'Load: _bulk in ~16 MB requests, streamed, sequential, auto ids, then _refresh, _forcemerge max_num_segments=1, _flush; ingest_seconds includes all of that and index creation. ' +
    'Q1/Q3/Q8 = _count (exact); word = match on input OR output; phrase = match_phrase on input OR output. Q2/Q5 = _search sort startedAt desc + id asc, size 50, track_total_hits false (SPEC asks for the 50 ids only). Q4 = term query on traceId, size 10000, track_total_hits true: a trace that the window would cut fails (inside the timed part). ' +
    'Q6 = terms agg on model (size 1000; sum_other_doc_count > 0 = cut = fail) + sum(inputTokens) + sum(outputTokens). Q7 = 2 steps: composite agg over traceId paged with after_key to the end (pages of 10000) with two filter sub-aggs; bucket_selector is not supported under composite (https://www.elastic.co/docs/reference/aggregations/search-aggregations-bucket-composite-aggregation), so the client keeps the traces with both span kinds (client_side); then roots of those traces sorted newest first via terms query chunks (client merges). Q7 time includes both steps. ' +
    'Queries run after container restart (new server process); cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: `index.translog.durability=${ing.effective?.['index.translog.durability']} (set at index creation; request = fsync and commit of the translog after every request, before the ack: https://www.elastic.co/docs/reference/elasticsearch/index-settings/translog). ` +
      'The load ends with refresh, force merge and _flush (a Lucene commit). The fsync runs in the Linux VM of Docker Desktop on a virtiofs bind mount of a macOS folder; whether the host then does a full flush (F_FULLFSYNC) was not checked.',
    caches_off: 'Shard request cache off: index.requests.cache.enable=false at creation (this covers _count too, which has no request_cache parameter) and request_cache=false on every _search (https://www.elastic.co/docs/reference/elasticsearch/rest-apis/shard-request-cache). ' +
      'Query (filter) cache off: index.queries.cache.enabled=false at creation (https://www.elastic.co/docs/reference/elasticsearch/configuration-reference/node-query-cache-settings). Kept on: OS file cache, fielddata/doc values in memory.',
    caches_checked,
    disk: diskFields([ing.snap, afterQueries], { bytes: ing.disk,
      note: '_stats primaries.store.size_in_bytes after the force merge and flush (the Lucene files of the one shard; no translog, no node or shard state); the same number as published_file_bytes after the load' }),
  }),
  ...runtimeFields({ laneFile: process.env.LANE_FILE || lane }),
  queries,
}, null, 1));
exitOnWrong(queries);
