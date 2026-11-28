// Elasticsearch 9.x over HTTP (Node fetch). One index, _bulk load, refresh + force-merge to 1 segment.
// usage: node bench/elasticsearch/run.mjs ingest|query <profile> [variant=default]   (server started by run.sh)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const [mode, profile = 'dev', variant = 'default'] = process.argv.slice(2);
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
const stateFile = path.join(import.meta.dirname, '.data', `${profile}-${variant}.ingest.json`);
const resultFile = path.join(root, 'results', `elasticsearch-${variant}-${profile}.json`);
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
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
    settings: { number_of_shards: 1, number_of_replicas: 0, refresh_interval: '-1', 'index.sort.field': 'startedAt', 'index.sort.order': 'desc', 'index.requests.cache.enable': false },
    mappings: { dynamic: 'strict', properties: {
      traceId: { type: 'keyword' }, userId: { type: 'keyword' }, spanId: { type: 'keyword' }, parentSpanId: { type: 'keyword' },
      name: { type: 'keyword' }, spanType: { type: 'keyword' }, model: { type: 'keyword' }, error: { type: 'keyword' },
      startedAt: { type: 'long' }, endedAt: { type: 'long' }, inputTokens: { type: 'long' }, outputTokens: { type: 'long' },
      input: { type: 'text' }, output: { type: 'text' } } },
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
  const st = await es('GET', `/${IDX}/_stats/store,docs`);
  const disk = st._all.primaries.store.size_in_bytes;
  if (n !== truth.spans || st._all.primaries.docs.count !== n) throw new Error(`loaded ${n}, es has ${st._all.primaries.docs.count}, truth ${truth.spans}`);
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk }));
  console.log(JSON.stringify({ engine: 'elasticsearch', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  process.exit(0);
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const search = (body) => es('POST', `/${IDX}/_search`, { track_total_hits: true, ...body });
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
    const times = [];
    let ok = true, bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await search({ query: { term: { traceId: t.traceId } }, size: 10000 }); // _source holds full input+output
      for (const h of r.hits.hits) bytes += h._source.input.length + h._source.output.length;
      times.push(ms(t0));
      ok &&= r.hits.total.value === t.spans && r.hits.hits.length === t.spans;
    }
    times.sort((a, b) => a - b);
    return [ok, `payload_chars=${bytes}`, times[times.length >> 1]];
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
    // Step 1: composite agg over traceId on spans of either kind; per-trace filter sub-aggs + bucket_selector keep traces having both.
    const hit = [];
    let after;
    do {
      const r = await search({ size: 0, track_total_hits: false,
        query: { bool: { should: [
          { bool: { filter: [{ term: { spanType: 'tool_call' } }, { exists: { field: 'error' } }] } },
          { bool: { filter: [{ term: { spanType: 'model_generation' } }, { term: { model: Q7_MODEL } }] } }], minimum_should_match: 1 } },
        aggs: { t: { composite: { size: 10000, sources: [{ id: { terms: { field: 'traceId' } } }], ...(after && { after }) },
          aggs: { err: { filter: { term: { spanType: 'tool_call' } } }, mod: { filter: { term: { spanType: 'model_generation' } } },
            both: { bucket_selector: { buckets_path: { e: 'err._count', m: 'mod._count' }, script: 'params.e > 0 && params.m > 0' } } } } } });
      for (const b of r.aggregations.t.buckets) hit.push(b.key.id);
      after = r.aggregations.t.after_key;
    } while (after);
    // Step 2: roots of those traces, newest first (chunked terms query, client-side merge of per-chunk top 50).
    const top = [];
    for (let i = 0; i < hit.length; i += 10000) {
      const r = await search({ query: { bool: { filter: [{ term: { spanType: 'agent_run' } }, { terms: { traceId: hit.slice(i, i + 10000) } }] } },
        sort: [{ startedAt: 'desc' }, { traceId: 'asc' }], size: 50, track_total_hits: false, _source: false, fields: ['traceId', 'startedAt'] });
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
  const warm = [...queries[id].warm_ms].sort((a, b) => a - b)[3];
  console.log(id, ok ? 'ok ' : 'FAIL', `cold=${queries[id].cold_ms}ms warm_p50=${warm}ms`, note);
}
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const info = await es('GET', '/');
fs.mkdirSync(path.dirname(resultFile), { recursive: true });
fs.writeFileSync(resultFile, JSON.stringify({
  engine: 'elasticsearch', variant, profile, version: info.version.number,
  settings: `Docker docker.elastic.co/elasticsearch/elasticsearch:9.5.7, single node, --memory ${process.env.ES_MEM}, data bind-mounted from bench/elasticsearch/.data. ` +
    `Non-default: xpack.security.enabled=false (no auth overhead, local only); discovery.type=single-node; ES_JAVA_OPTS -Xms/-Xmx = ${process.env.ES_HEAP} (half the container, rest for Lucene OS file cache); ` +
    'cluster.routing.allocation.disk.threshold_enabled=false (Docker disk may be near full watermarks, would block shard allocation). ' +
    'Index: 1 shard, 0 replicas (single node), refresh_interval=-1 during load then restored to 1s, request cache off (index.requests.cache.enable=false: no saved answers for size=0 counts and aggs, like the other engines), index sort startedAt desc (Q2/Q5/Q7 sort by startedAt desc: early termination on the sorted segment; costs some ingest time). ' +
    'Mapping dynamic:strict; ids/spanType/model/userId/name/error = keyword (error: exists query = IS NOT NULL), times/tokens = long, input/output = text (standard analyzer, default positions for phrases). ' +
    '_source stored (default): Q4 reads full input+output from it; doubles the text on disk but is the only way to return the text. Default codec (LZ4). ' +
    'Load: _bulk in ~16 MB requests, streamed, sequential, auto ids, then _refresh, _forcemerge max_num_segments=1, _flush; ingest_seconds includes all of that and index creation. ' +
    'disk_bytes = _stats primaries store size_in_bytes after merge (Lucene segments only, not translog). ' +
    'Q1/Q3/Q8 = _count; word = match on input OR output; phrase = match_phrase on input OR output. Q2/Q5 = _search sort startedAt desc + id asc, track_total_hits true. ' +
    'Q6 = terms agg on model + sum(inputTokens) + sum(outputTokens). Q7 = 2 steps: composite agg over traceId (pages of 10000) with filter sub-aggs + bucket_selector keeps traces with both span kinds (count is exact), then roots of those traces sorted newest first via terms query chunks (client merges). Q7 time includes both steps. ' +
    'Queries run after container restart (new server process); cold_ms: OS file cache may be warm.',
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), disk_bytes: ing.disk, raw_bytes: truth.bytes, queries,
}, null, 1));
