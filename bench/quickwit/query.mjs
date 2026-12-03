// The node part of the Quickwit harness (the server is started by bench/quickwit/run.sh). REST, built-in fetch.
// usage: node query.mjs load <profile> <variant> <t0> <t1> <t2> <legacy disk bytes> <splits>
//          after the load, server open, before any query: the state file with the disk inventory (bench/fair-disk.mjs)
//        node query.mjs query <profile> <variant>   Q1..Q8, checks against the truth, the result file
import fs from 'node:fs';
import path from 'node:path';
import { resultFile, checkQ4Trace, useQ4Ref, fairFields, runtimeFields, checkSettings, exitOnWrong, finishQueries, errorNote } from '../fair.mjs';
import { snapshot, diskFields, namedFiles, variantPaths } from '../fair-disk.mjs';
import { cacheHits } from './metrics.mjs';

const [mode, profile, variant, ...args] = process.argv.slice(2);
if (!['load', 'query'].includes(mode) || !profile || variant !== 'default') throw new Error('usage: query.mjs <load|query> <profile> default [...]');
const ROOT = new URL('../../', import.meta.url).pathname;
const truth = JSON.parse(fs.readFileSync(`${ROOT}data/${profile}/truth.json`, 'utf8'));
// The store of this variant = the bind mount of the data_dir /quickwit/qwdata (run.sh). The state file is outside it.
const { store, state: stateFile } = variantPaths(import.meta.dirname, profile, variant);
const HOST = 'http://127.0.0.1:7280';
const BASE = `${HOST}/api/v1`;
const getJson = async p => {
  const r = await fetch(HOST + p);
  if (!r.ok) throw new Error(`GET ${p}: ${r.status}`);
  return r.json();
};

// ---- Disk (bench/fair-disk.mjs) ----
// W by kind, paths relative to the data_dir: indexes/<index>/<split>.split (the splits), the file metastore (metastore.json
// per index, indexes_states.json), queues/ and wal/ (ingest API logs; local-ingest does not use them), indexing/ (scratch).
const RULES = [[/^indexes\/[^/]+\/[^/]+\.split$/, 'data'], [/(^|\/)(metastore|indexes_states)\.json$/, 'metadata'],
  [/^(queues|wal)\//, 'wal'], [/^indexing\//, 'temp'], [/cache/, 'cache']];
const BOUNDARY = 'one root: the store of this variant = the data_dir /quickwit/qwdata (splits, file metastore, queues, indexing scratch). ' +
  'Outside on purpose: Quickwit logs to stdout (docker logs), the read-only node.yaml mount, the image.';
// L: the .split files of the Published splits of the metastore (GET /api/v1/indexes/spans/splits, paginated; Split is
// split_state + the flattened SplitMetadata: quickwit-metastore/src/split_metadata.rs, quickwit-serve/src/index_api/split_resource.rs
// at v0.9.3), each <index_uri>/<split_id>.split on the host side of the bind mount, stat'ed. describe's size_published_splits
// (the sum of the published splits' footer ends: index_resource.rs) is the cross-check. The split list is read before and
// after the walk: a change (a merge of the server) makes the walk run again.
const readPublished = async () => {
  const d = await getJson('/api/v1/indexes/spans/describe');
  const m = /^file:\/\/\/quickwit\/qwdata(\/.*)?$/.exec(String(d.index_uri));
  if (!m) throw new Error(`index_uri ${d.index_uri} is not under file:///quickwit/qwdata`);
  const dir = path.join(store, m[1] ?? '');
  const ids = new Set();
  for (let offset = 0; ; offset += 1000) {
    const page = (await getJson(`/api/v1/indexes/spans/splits?split_states=Published&offset=${offset}&limit=1000`)).splits;
    for (const s of page) if (s.split_state === 'Published') ids.add(s.split_id);
    if (page.length < 1000) break;
  }
  if (ids.size !== d.num_published_splits) throw new Error(`the split list gave ${ids.size} published splits, describe ${d.num_published_splits}`);
  const sorted = [...ids].sort();
  const { bytes, files } = namedFiles(sorted.map(id => path.join(dir, `${id}.split`)));
  return { key: sorted.join(), published: { bytes, files, exact: true,
    method: 'st_size of <index_uri>/<split_id>.split of every Published split (GET /api/v1/indexes/spans/splits), mapped to the host',
    cross_check: { size_published_splits: d.size_published_splits, num_published_splits: d.num_published_splits } } };
};
const settledSnapshot = async phase => {
  for (let i = 0; i < 3; i++) {
    const a = await readPublished();
    const snap = snapshot({ phase, roots: [store], rules: RULES, published: a.published, boundary: BOUNDARY });
    if ((await readPublished()).key === a.key) return snap;
  }
  throw new Error('the published splits changed during each of 3 disk inventories');
};

if (mode === 'load') {
  const [t0, t1, t2, disk_bytes, splits] = args.map(Number);
  if (![t0, t1, t2, disk_bytes, splits].every(Number.isFinite)) throw new Error('load: give <t0> <t1> <t2> <legacy disk bytes> <splits>');
  const after_load = await settledSnapshot('after-load');
  fs.writeFileSync(stateFile, JSON.stringify({ ingest_seconds: (t1 - t0) / 1000, server_ready_seconds: (t2 - t1) / 1000, disk_bytes, splits, after_load }, null, 1));
  const { folder_file_bytes: W, folder_allocated_bytes: A, published_file_bytes: L } = after_load;
  console.log(JSON.stringify({ ingest_seconds: (t1 - t0) / 1000, disk_bytes, splits, W: W.bytes, A: A.bytes, L: L.bytes, problems: after_load.problems }));
  process.exit(0);
}

// ---- query mode ----
if (!process.env.LANE_FILE) throw new Error('LANE_FILE is not set: run bench/quickwit/run.sh (bench/lane.sh)');
useQ4Ref(`${ROOT}data/${profile}`); // the reference of the Q4 value check (bench/q4-ref.mjs)
const ingest = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
// The two caches must be off in the server that answers, before the first timed query. GET /api/v1/config is the NodeConfig
// as JSON (quickwit-serve/src/node_info_handler.rs); its searcher is `searcher_config`, each cache a CacheConfig whose capacity
// is a bytesize 2.x ByteSize, written as text ("0 B"; quickwit-config/src/node_config/mod.rs, Cargo.toml bytesize 2.4, at v0.9.3).
// Any written form of zero (0, "0", "0B", "0 B", "0 KiB") reads as 0; anything else stays as it is and fails the check.
const zero = v => (/^\s*0+(\.0+)?\s*([KMGTP]i?)?B?\s*$/i.test(String(v)) ? 0 : v);
const sc = (await getJson('/api/v1/config')).searcher_config ?? {};
const cachesRead = checkSettings({ partial_request_cache_capacity: 0, predicate_cache_capacity: 0 },
  { partial_request_cache_capacity: zero(sc.partial_request_cache?.capacity), predicate_cache_capacity: zero(sc.predicate_cache?.capacity) },
  'quickwit GET /api/v1/config searcher_config');
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const FROM = new Date(AGG_FROM).toISOString();
const word = w => `(input:${w} OR output:${w})`;

// A partial answer is an error, never a time: the Elastic-compatible API answers 200 with the failed splits counted in
// _shards.failed (convert_to_es_search_response, quickwit-serve/src/elasticsearch_api/rest_handler.rs at v0.9.3).
async function post(url, body) {
  const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  const j = await r.json();
  if (!r.ok || j.errors?.length || j.timed_out || j._shards?.failed > 0) throw new Error(`${r.status} ${JSON.stringify(j).slice(0, 500)}`);
  return j;
}
// Native search API: exact counts (count_all) and aggregations.
const search = body => post(`${BASE}/spans/search`, body);
// Elastic-compatible API: needed for _source_includes (projection) and an explicit sort direction.
const es = (body, fields) => post(`${BASE}/_elastic/spans/_search?_source_includes=${fields.join(',')}`, body);

// Newest 50 by startedAt desc, ties by id asc. Quickwit cannot sort on a text field, so the id
// tie-break is done in the client: fetch 51; if the 50th and 51st share a timestamp, fetch every
// doc at that timestamp too, then sort (ts desc, id asc) locally. Exact.
async function newest50(query, idField) {
  const qs = q => ({ query: { query_string: { query: q } }, size: 51, sort: [{ startedAt: { order: 'desc' } }], track_total_hits: false });
  const top = (await es(qs(query), [idField, 'startedAt'])).hits.hits.map(h => h._source);
  let rows = top.slice(0, 50);
  if (top.length === 51 && top[49].startedAt === top[50].startedAt) {
    const t = top[49].startedAt, iso = new Date(t).toISOString();
    const tied = (await es({ ...qs(`(${query}) AND startedAt:[${iso} TO ${iso}]`), size: 10_000 }, [idField, 'startedAt'])).hits.hits.map(h => h._source);
    if (tied.length >= 10_000) throw new Error(`10000 or more hits tie at ${iso}: the tie fetch may be cut`); // no silent truncation
    rows = [...top.filter(r => r.startedAt > t), ...tied];
  }
  rows.sort((a, b) => b.startedAt - a.startedAt || (a[idField] < b[idField] ? -1 : 1));
  return rows.slice(0, 50).map(r => r[idField]);
}

// Exact set of traceIds via a terms agg; fails loudly if the agg is not exact (sum_other_doc_count > 0 = buckets cut off;
// more than aggregation_bucket_limit = 65000 buckets is an error of the engine, node-config.md v0.9.3). So Q7 is exhaustive or a FAIL.
async function traceIds(query) {
  const j = await search({ query, max_hits: 0, aggs: { t: { terms: { field: 'traceId', size: 65_000, shard_size: 65_000 } } } });
  const a = j.aggregations.t;
  if (a.sum_other_doc_count !== 0 || a.doc_count_error_upper_bound !== 0) throw new Error(`terms agg not exact: other=${a.sum_other_doc_count} err=${a.doc_count_error_upper_bound}`);
  return a.buckets.map(b => b.key);
}
const inSet = ids => `traceId:IN [${ids.join(' ')}]`;

const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const count = async q => (await search({ query: q, max_hits: 0 })).num_hits;

const Q = {
  Q1: { run: () => count(word(RARE)), check: v => [v === truth.q1_rare_spans, `got ${v} want ${truth.q1_rare_spans}`] },
  Q2: { run: () => newest50(word(COMMON), 'spanId'), check: v => [eq(v, truth.q2_newest50), `got ${v.length} ids, first ${v[0]}`] },
  Q3: {
    run: () => count(`input:"${PHRASE}" OR output:"${PHRASE}"`),
    check: v => [v === truth.q3_phrase_spans, `got ${v} want ${truth.q3_phrase_spans}`],
  },
  Q4: {
    // One trace per call; the run loop times each trace separately and takes the median.
    perTrace: true,
    run: async traceId => {
      const j = await search({ query: `traceId:${traceId}`, max_hits: 10_000 });
      let bytes = 0;
      for (const h of j.hits) bytes += (h.input?.length ?? 0) + (h.output?.length ?? 0); // the text is read in the client
      return { hits: j.hits, bytes };
    },
  },
  Q5: { run: () => newest50(`spanType:agent_run AND userId:${Q5_USER}`, 'traceId'), check: v => [eq(v, truth.q5_newest50), `got ${v.length} ids`] },
  Q6: {
    run: async () => {
      const j = await search({
        query: `spanType:model_generation AND startedAt:[${FROM} TO *]`, max_hits: 0,
        aggs: { m: { terms: { field: 'model', size: 1000 }, aggs: { i: { sum: { field: 'inputTokens' } }, o: { sum: { field: 'outputTokens' } } } } },
      });
      const a = j.aggregations.m;
      if (a.sum_other_doc_count !== 0) throw new Error('model terms agg not exact');
      return Object.fromEntries(a.buckets.map(b => [b.key, b.i.value + b.o.value]));
    },
    check: v => {
      const w = truth.q6_tokens_by_model;
      return [Object.keys(w).length === Object.keys(v).length && Object.keys(w).every(k => v[k] === w[k]), `got ${JSON.stringify(v)} want ${JSON.stringify(w)}`];
    },
  },
  Q7: {
    // No joins: 3 round trips. A = traces with a failed tool_call; B = A ∩ traces with a Q7_MODEL generation
    // (the A set is pushed into the 2nd query as a term set); then newest 50 roots among B.
    run: async () => {
      const a = await traceIds('spanType:tool_call AND error:*');
      if (!a.length) return { count: 0, ids: [] };
      const b = await traceIds(`spanType:model_generation AND model:${Q7_MODEL} AND ${inSet(a)}`);
      if (!b.length) return { count: 0, ids: [] };
      return { count: b.length, ids: await newest50(`spanType:agent_run AND ${inSet(b)}`, 'traceId') };
    },
    check: v => [v.count === truth.q7_traces && eq(v.ids, truth.q7_newest50), `got count ${v.count} want ${truth.q7_traces}, ids match ${eq(v.ids, truth.q7_newest50)}`],
  },
  Q8: {
    run: () => count(`${word(COMMON)} AND spanType:tool_call AND startedAt:[${FROM} TO *]`),
    check: v => [v === truth.q8_spans, `got ${v} want ${truth.q8_spans}`],
  },
};

const median = xs => { const s = [...xs].sort((a, b) => a - b); return s[Math.floor(s.length / 2)]; };
const r1 = x => Math.round(x * 100) / 100;
const queries = {};
for (const [id, q] of Object.entries(Q)) {
  const times = [];
  let ok = true, note = '';
  try {
    for (let i = 0; i < 8; i++) {
      if (q.perTrace) {
        const per = [];
        for (const t of truth.q4_traces) {
          const t0 = performance.now();
          const v = await q.run(t.traceId);
          per.push(performance.now() - t0);
          // outside the timed part: all 14 fields back and equal to the source (bench/fair.mjs). A null field is not stored
          // by Quickwit and comes back missing; checkQ4Trace reads a missing field as null, as the source has it.
          const [good, why] = checkQ4Trace(v.hits, t);
          if (!good && ok) { ok = false; note = why; }
        }
        times.push(median(per));
      } else {
        const t0 = performance.now();
        const v = await q.run();
        times.push(performance.now() - t0);
        const [good, why] = q.check(v);
        if (!good && ok) { ok = false; note = why; } // keep the first failure
      }
    }
  } catch (e) { ok = false; note = errorNote(e); } // code + hash, never the raw text (bench/fair.mjs)
  if (q.perTrace && ok) note = `per run: median ms over ${truth.q4_traces.length} traces, each fetched with all fields incl. full input+output; every span checked field by field outside the timer`;
  if (id === 'Q7' && ok) note = '3 round trips: terms agg (failed tool_call traceIds) -> terms agg (model filter + traceId IN set) -> newest 50 roots';
  if ((id === 'Q2' || id === 'Q5') && ok) note = 'sort startedAt desc in engine; id tie-break in client (Quickwit cannot sort on text fields)';
  note = (note ? note + '. ' : '') + 'cold = 1st run after server restart, OS cache may be warm';
  queries[id] = { ok, cold_ms: times[0] != null ? r1(times[0]) : null, warm_ms: times.slice(1).map(r1), median_warm_ms: times.length > 1 ? r1(median(times.slice(1))) : null, note };
  console.log(id, ok ? 'ok' : 'FAIL', queries[id].cold_ms, queries[id].median_warm_ms, note);
}

finishQueries(queries); // every Q1..Q8 has a record and a status (bench/fair.mjs)

// Run-time facts: the version, and the cache counters after the queries. The counters of both caches (quickwit_cache_* with
// component_name "partial_request" / "predicate": quickwit-storage/src/metrics.rs at v0.9.3) must show no hit: a hit means a
// warm time came from a cache, and the run fails here (no result file).
const version = (await getJson('/api/v1/version').catch(() => null))?.build?.version ?? null; // a missing fact is null, never invented
const mres = await fetch(`${HOST}/metrics`).catch(() => null);
const metrics = mres ? await mres.text() : '';
const cacheLines = metrics.split('\n').filter(l => /^quickwit_cache_\w+\{[^}]*component_name="(partial_request|predicate)"/.test(l));
// Missing counters are UNKNOWN, not 0 hits (bench/quickwit/metrics.mjs, review M1): either way the run fails below,
// after the result file is written, so the evidence is kept.
const { hits, why: hitsWhy } = cacheHits(mres?.status ?? 0, metrics);
if (hits !== 0) { console.error(`quickwit cache counters: ${hits === 'unknown' ? `unknown (${hitsWhy})` : `${hits} hits during the queries`}: the times are not valid`); process.exitCode = 1; }
const after_queries = snapshot({ phase: 'after-queries', roots: [store], rules: RULES,
  published: { bytes: null, reason: 'not measured after the queries' }, boundary: BOUNDARY });
const LANE = `server lane SERVER_MEM=${process.env.SERVER_MEM} SERVER_CPUS=${process.env.SERVER_CPUS} (bench/lane.sh: --memory = --memory-swap, --cpus; what Docker applied is in runtime.container)`;
const SETTINGS = `Docker ${process.env.IMAGE} (QUICKWIT_IMAGE overrides; the doc and source links are for the pin v0.9.3), a fresh container per step, every container ` +
  `(index creation, local-ingest, server) in the ${LANE}; before ANU-70 Quickwit ran with no memory limit. Quickwit's own budgets are its defaults (not sized to the lane). ` +
  'Node config bench/quickwit/node.yaml: searcher.partial_request_cache_capacity=0 and searcher.predicate_cache_capacity=0 (answer and intermediate-result caches off), all else default (file metastore + local file storage). ' +
  'Index config bench/quickwit/index.yaml: mode strict; input/output default tokenizer with record:position (phrase queries); ids/userId/spanType/model raw tokenizer, fast where filtered/aggregated; startedAt datetime timestamp_field, fast, ms precision; ' +
  'inputTokens/outputTokens u64 fast; index_field_presence:true (non-default, for error:* = IS NOT NULL in Q7). Default indexing_settings and merge policy. ' +
  'Ingest via `quickwit tool local-ingest` (single process bulk file load, no 10MiB ingest-API request limit); its exit status is kept and its "Indexed N documents" must equal the span count; ' +
  'ingest_seconds = that process wall time incl. docker start (ends after splits published). server_ready_seconds = new server start until all spans searchable, not in ingest_seconds. ' +
  'disk_bytes (legacy) = du of qwdata/indexes/spans (splits + metastore.json), as before.';
const out = {
  engine: 'quickwit', variant, profile, version,
  settings: `${SETTINGS} Caches read back before the queries (GET /api/v1/config): ${JSON.stringify(cachesRead)}. Their counters after the queries (/metrics): ${cacheLines.join('; ') || 'none found'}.`,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: 'The load is `quickwit tool local-ingest`: its end (= the acknowledgment) comes after every split is published. Local file storage put() writes a temp file, flush + sync_data (fdatasync), ' +
      'rename, then sync_data on the parent directory (quickwit/quickwit-storage/src/local_file_storage.rs at v0.9.3); the file metastore is written through the same storage. ' +
      'Not traced: that every split upload goes through put(). The ingest API (not used here) has its own WAL with another policy. ' +
      'In Docker the sync is the one of the Linux VM of Docker Desktop on a bind mount: whether it reaches the Mac disk as F_FULLFSYNC was not checked.',
    caches_off: 'searcher.partial_request_cache_capacity=0 (the leaf results of a request per split; "It can be disabled by setting the size to 0", https://github.com/quickwit-oss/quickwit/blob/v0.9.3/docs/configuration/node-config.md) and ' +
      'searcher.predicate_cache_capacity=0 (the matching documents per split and query AST, an intermediate-result cache, default 256 MB: quickwit/quickwit-search/src/leaf_cache.rs at v0.9.3), both in bench/quickwit/node.yaml; ' +
      'a capacity of 0 admits no entry (quickwit/quickwit-storage/src/cache/base_cache.rs). Fast-field and split-footer caches stay on (data caches).',
    caches_checked: { config_before_queries: cachesRead, cache_hits_after_queries: hits, ...(hitsWhy ? { cache_hits_unknown_because: hitsWhy } : {}), counters_after_queries: cacheLines },
    disk: diskFields([ingest.after_load, after_queries], { bytes: ingest.disk_bytes,
      note: 'du -sk (allocated KiB x 1024) of qwdata/indexes/spans after the load: the split files and metastore.json of the index, not the rest of the data_dir' }),
  }),
  ...runtimeFields({ laneFile: process.env.LANE_FILE }),
  ingest_seconds: ingest.ingest_seconds,
  ingest_spans_per_sec: Math.round(truth.spans / ingest.ingest_seconds),
  raw_bytes: truth.bytes,
  splits: ingest.splits, server_ready_seconds: ingest.server_ready_seconds,
  queries,
};
const file = resultFile(`quickwit-${variant}-${profile}.json`);
fs.writeFileSync(file, JSON.stringify(out, null, 1));
console.log('wrote', file);
exitOnWrong(queries);
