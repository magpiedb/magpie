// Runs Q1-Q8 against a running Quickwit (REST, built-in fetch), checks truth, writes the result file.
// usage: node query.mjs <profile> <variant> <ingestJsonFile>
import fs from 'node:fs';
import { resultFile, checkQ4Trace, useQ4Ref, fairFields, pathBytes, exitOnWrong, finishQueries, errorNote } from '../fair.mjs';

const [profile, variant, ingestFile] = process.argv.slice(2);
const ROOT = new URL('../../', import.meta.url).pathname;
const truth = JSON.parse(fs.readFileSync(`${ROOT}data/${profile}/truth.json`, 'utf8'));
useQ4Ref(`${ROOT}data/${profile}`); // the reference of the Q4 value check (bench/q4-ref.mjs)
const ingest = JSON.parse(fs.readFileSync(ingestFile, 'utf8'));
const BASE = 'http://127.0.0.1:7280/api/v1';
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const FROM = new Date(AGG_FROM).toISOString();
const word = w => `(input:${w} OR output:${w})`;

async function post(url, body) {
  const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  const j = await r.json();
  if (!r.ok || j.errors?.length) throw new Error(`${r.status} ${JSON.stringify(j).slice(0, 500)}`);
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

// Run-time facts: the version, the effective node config, the partial-request cache counters, the published split bytes.
const get = async p => (await fetch(`http://127.0.0.1:7280${p}`)).text();
const tryJson = async p => { try { return JSON.parse(await get(p)); } catch { return null; } }; // a missing fact is null, never invented
const version = (await tryJson('/api/v1/version'))?.build?.version ?? null;
let cacheCfg = 'GET /api/v1/config failed';
try {
  const cfg = JSON.parse(await get('/api/v1/config'));
  cacheCfg = JSON.stringify(Object.fromEntries(Object.entries(cfg.searcher ?? {}).filter(([k]) => k.includes('partial'))));
} catch (e) { cacheCfg += `: ${errorNote(e, 'CONFIG_ERROR')}`; }
const cacheMetrics = (await get('/metrics').catch(() => '')).split('\n').filter(l => l.startsWith('quickwit_cache_') && l.includes('partial_request')).join('; ');
const describe = (await tryJson('/api/v1/indexes/spans/describe')) ?? {};
const DATA = new URL('.data', import.meta.url).pathname;
const out = {
  engine: 'quickwit', variant, profile, version,
  settings: `${ingest.settings} Effective searcher partial request cache (GET /api/v1/config): ${cacheCfg}. Its counters after the queries (/metrics): ${cacheMetrics || 'none found'}.`,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: 'The load is `quickwit tool local-ingest`: its end (= the acknowledgment) comes after every split is published. Local file storage put() writes a temp file, flush + sync_data (fdatasync), ' +
      'rename, then sync_data on the parent directory (quickwit/quickwit-storage/src/local_file_storage.rs at v0.9.3); the file metastore is written through the same storage. ' +
      'Not traced: that every split upload goes through put(). The ingest API (not used here) has its own WAL with another policy. ' +
      'In Docker the sync is the one of the Linux VM of Docker Desktop on a bind mount: whether it reaches the Mac disk as F_FULLFSYNC was not checked.',
    caches_off: `searcher.partial_request_cache_capacity=0 in bench/quickwit/node.yaml ("It can be disabled by setting the size to 0", https://github.com/quickwit-oss/quickwit/blob/v0.9.3/docs/configuration/node-config.md); effective: ${cacheCfg}. ` +
      'It is the only answer cache of the searcher; fast_field, split_footer and predicate caches stay on (data caches).',
    disk_live_bytes: describe.size_published_splits ?? null,
    disk_store_bytes: pathBytes(DATA),
    disk_note: 'live = size_published_splits of GET /api/v1/indexes/spans/describe (the split files: doc store, term dictionaries with positions, fast fields). ' +
      'store = file lengths of the whole qwdata directory (splits, file metastore, indexing and ingest queues, caches the node keeps on disk), measured from the host side of the bind mount after the queries. disk_bytes = du of qwdata/indexes/spans, as before.',
  }),
  ingest_seconds: ingest.ingest_seconds,
  ingest_spans_per_sec: Math.round(truth.spans / ingest.ingest_seconds),
  disk_bytes: ingest.disk_bytes, raw_bytes: truth.bytes,
  splits: ingest.splits, server_ready_seconds: ingest.server_ready_seconds,
  queries,
};
const file = resultFile(`quickwit-${variant}-${profile}.json`);
fs.writeFileSync(file, JSON.stringify(out, null, 1));
console.log('wrote', file);
exitOnWrong(queries);
