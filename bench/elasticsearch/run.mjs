// Elasticsearch 9.x over HTTP (Node fetch). One index, _bulk load, refresh + force-merge to 1 segment.
// usage: node bench/elasticsearch/run.mjs ingest|query <profile> [variant=default]   (server started by run.sh)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { resultFile as fairResultFile, checkQ4Trace, useQ4Ref, fairFields, exitOnWrong } from '../fair.mjs';

const [mode, profile = 'dev', variant = 'default'] = process.argv.slice(2);
if (!['default', 'best_compression'].includes(variant)) throw new Error(`unknown variant ${variant}`);
// best_compression: the two settings the "tune for disk usage" page names for this case (https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/disk-usage):
// index.codec=best_compression (https://www.elastic.co/docs/reference/elasticsearch/index-settings/index-modules) and norms off on the text fields,
// since no query here scores (https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/norms). Positions stay on (index_options default), so phrases work.
const SMALL = variant === 'best_compression';
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const stateFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.ingest.json`);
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
  const st = await es('GET', `/${IDX}/_stats/store,translog,docs`); // https://www.elastic.co/docs/api/elasticsearch/operation/operation-indices-stats
  const disk = st._all.primaries.store.size_in_bytes;
  const translog = st._all.primaries.translog.size_in_bytes;
  if (n !== truth.spans || st._all.primaries.docs.count !== n) throw new Error(`loaded ${n}, es has ${st._all.primaries.docs.count}, truth ${truth.spans}`);
  const set = (await es('GET', `/${IDX}/_settings?include_defaults=true&flat_settings=true`))[IDX];
  const eff = k => set.settings[k] ?? set.defaults[k];
  const effective = Object.fromEntries(['index.codec', 'index.translog.durability', 'index.queries.cache.enabled', 'index.requests.cache.enable'].map(k => [k, eff(k)]));
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, translog, effective }));
  console.log(JSON.stringify({ engine: 'elasticsearch', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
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

const Q = {
  Q1: async () => { const n = await count(word(RARE)); return [n === truth.q1_rare_spans, `count=${n}`]; },
  Q2: async () => {
    const r = await search({ query: word(COMMON), sort: SORT, size: 50, _source: false, fields: ['spanId'] });
    return [same(r.hits.hits.map(h => h.fields.spanId[0]), truth.q2_newest50), `rows=${r.hits.hits.length}`];
  },
  Q3: async () => { const n = await count(phrase(PHRASE)); return [n === truth.q3_phrase_spans, `count=${n}`]; },
  Q4: async () => {
    const times = [], got = [];
    let ok = true, bytes = 0, why = '';
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await search({ query: { term: { traceId: t.traceId } }, size: 10000, track_total_hits: true }); // _source holds full input+output
      for (const h of r.hits.hits) bytes += h._source.input.length + h._source.output.length;
      times.push(ms(t0));
      got.push([r, t]);
    }
    for (const [r, t] of got) { // outside the timed part: every span with all 14 fields, as sent
      let [good, w] = checkQ4Trace(r.hits.hits.map(h => h._source), t);
      if (good && r.hits.total.value !== t.spans) [good, w] = [false, `trace ${t.traceId}: total ${r.hits.total.value}, truth ${t.spans}`];
      if (!good && ok) why = w;
      ok &&= good;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}${why && ' ' + why}`, times[times.length >> 1]];
  },
  Q5: async () => {
    const r = await search({ query: { bool: { filter: [{ term: { spanType: 'agent_run' } }, { term: { userId: Q5_USER } }] } },
      sort: [{ startedAt: 'desc' }, { traceId: 'asc' }], size: 50, _source: false, fields: ['traceId'] });
    return [same(r.hits.hits.map(h => h.fields.traceId[0]), truth.q5_newest50), `rows=${r.hits.hits.length}`];
  },
  Q6: async () => {
    const r = await search({ size: 0, track_total_hits: false,
      query: { bool: { filter: [{ term: { spanType: 'model_generation' } }, { range: { startedAt: { gte: AGG_FROM } } }] } },
      aggs: { m: { terms: { field: 'model', size: 1000 }, aggs: { i: { sum: { field: 'inputTokens' } }, o: { sum: { field: 'outputTokens' } } } } } });
    const got = Object.fromEntries(r.aggregations.m.buckets.map(b => [b.key, b.i.value + b.o.value]));
    return [Object.entries(truth.q6_tokens_by_model).every(([k, v]) => got[k] === v) && Object.keys(got).length === Object.keys(truth.q6_tokens_by_model).length, `groups=${Object.keys(got).length}`];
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
    return [hit.length === truth.q7_traces && same(top.slice(0, 50).map(x => x[1]), truth.q7_newest50), `count=${hit.length}`];
  },
  Q8: async () => {
    const n = await count({ bool: { filter: [word(COMMON), { term: { spanType: 'tool_call' } }, { range: { startedAt: { gte: AGG_FROM } } }] } });
    return [n === truth.q8_spans, `count=${n}`];
  },
};

const queries = {};
for (const [id, fn] of Object.entries(Q)) {
  const runs = [];
  let ok = true, note = '';
  for (let i = 0; i < 8; i++) {
    const t0 = process.hrtime.bigint();
    let res;
    try { res = await fn(); } catch (e) { res = [false, `error: ${String(e.message).slice(0, 200)}`]; }
    runs.push(res[2] ?? ms(t0)); // Q4 reports its own per-trace median
    ok &&= res[0];
    note = res[1];
  }
  queries[id] = { ok, cold_ms: +runs[0].toFixed(3), warm_ms: runs.slice(1).map(x => +x.toFixed(3)), note };
  if (id === 'Q7') Object.assign(queries[id], { client_side: true, note: `${note}; client_side: the harness keeps the composite buckets (traceId) where both filter counts are > 0, and merges the top 50 of the root-span searches` });
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const info = await es('GET', '/');
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'elasticsearch', variant, profile, version: info.version.number,
  settings: `Docker ${process.env.ES_IMAGE}, new container per run, single node, --memory ${process.env.ES_MEM}, data bind-mounted from bench/elasticsearch/.data (emptied before each run). ` +
    `Non-default: xpack.security.enabled=false (no auth overhead, local only); discovery.type=single-node; ES_JAVA_OPTS -Xms/-Xmx = ${process.env.ES_HEAP} (half the container, rest for Lucene OS file cache: https://www.elastic.co/docs/reference/elasticsearch/jvm-settings); ` +
    'cluster.routing.allocation.disk.threshold_enabled=false (Docker disk may be near full watermarks, would block shard allocation). ' +
    'Index: 1 shard, 0 replicas (single node), refresh_interval=-1 during load then restored to 1s, index sort startedAt desc (Q2/Q5/Q7 sort by startedAt desc: early termination on the sorted segment; costs some ingest time). ' +
    `Effective index settings (read after the load): ${JSON.stringify(ing.effective ?? {})}. ` +
    'Mapping dynamic:strict; ids/spanType/model/userId/name/error = keyword (error: exists query = IS NOT NULL), times/tokens = long, input/output = text (standard analyzer, index_options default = positions, so phrases work). ' +
    (SMALL ? 'Variant best_compression: index.codec=best_compression (ZSTD; https://www.elastic.co/docs/reference/elasticsearch/index-settings/index-modules) and norms:false on input/output (no query here scores; https://www.elastic.co/docs/reference/elasticsearch/mapping-reference/norms), as the disk-usage page advises (https://www.elastic.co/docs/deploy-manage/production-guidance/optimize-performance/disk-usage). '
      : 'Variant default: default codec (LZ4) and norms on (Elasticsearch defaults). ') +
    '_source stored (default): Q4 reads full input+output from it; it is the only way to return the text. ' +
    'Load: _bulk in ~16 MB requests, streamed, sequential, auto ids, then _refresh, _forcemerge max_num_segments=1, _flush; ingest_seconds includes all of that and index creation. ' +
    'disk_bytes = _stats primaries store size_in_bytes after merge (Lucene segments only, not translog). ' +
    'Q1/Q3/Q8 = _count (exact); word = match on input OR output; phrase = match_phrase on input OR output. Q2/Q5 = _search sort startedAt desc + id asc, size 50, track_total_hits false (SPEC asks for the 50 ids only). Q4 = term query on traceId, size 10000, track_total_hits true (proves no span was cut by the size). ' +
    'Q6 = terms agg on model + sum(inputTokens) + sum(outputTokens). Q7 = 2 steps: composite agg over traceId paged with after_key to the end (pages of 10000) with two filter sub-aggs; bucket_selector is not supported under composite (https://www.elastic.co/docs/reference/aggregations/search-aggregations-bucket-composite-aggregation), so the client keeps the traces with both span kinds (client_side); then roots of those traces sorted newest first via terms query chunks (client merges). Q7 time includes both steps. ' +
    'Queries run after container restart (new server process); cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: `index.translog.durability=${ing.effective?.['index.translog.durability']} (set at index creation; request = fsync and commit of the translog after every request, before the ack: https://www.elastic.co/docs/reference/elasticsearch/index-settings/translog). ` +
      'The load ends with refresh, force merge and _flush (a Lucene commit). The fsync runs in the Linux VM of Docker Desktop on a virtiofs bind mount of a macOS folder; whether the host then does a full flush (F_FULLFSYNC) was not checked.',
    caches_off: 'Shard request cache off: index.requests.cache.enable=false at creation (this covers _count too, which has no request_cache parameter) and request_cache=false on every _search (https://www.elastic.co/docs/reference/elasticsearch/rest-apis/shard-request-cache). ' +
      'Query (filter) cache off: index.queries.cache.enabled=false at creation (https://www.elastic.co/docs/reference/elasticsearch/configuration-reference/node-query-cache-settings). Kept on: OS file cache, fielddata/doc values in memory.',
    disk_live_bytes: ing.disk,
    disk_store_bytes: ing.translog == null ? null : ing.disk + ing.translog,
    disk_note: 'Measured after the load, from the indices stats API (https://www.elastic.co/docs/api/elasticsearch/operation/operation-indices-stats). live = _all.primaries.store.size_in_bytes (Lucene files of the one shard: text, _source, doc values, every index). ' +
      `store = live + _all.primaries.translog.size_in_bytes (${ing.translog}). Not counted: the node and cluster state files under the data path.`,
  }),
  queries,
}, null, 1));
exitOnWrong(queries);
