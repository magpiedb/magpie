// Runs Q1-Q8 against a running Quickwit (REST, built-in fetch), checks truth, writes the result file.
// usage: node query.mjs <profile> <variant> <ingestJsonFile>
import fs from 'node:fs';

const [profile, variant, ingestFile] = process.argv.slice(2);
const ROOT = new URL('../../', import.meta.url).pathname;
const truth = JSON.parse(fs.readFileSync(`${ROOT}data/${profile}/truth.json`, 'utf8'));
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
    rows = [...top.filter(r => r.startedAt > t), ...tied];
  }
  rows.sort((a, b) => b.startedAt - a.startedAt || (a[idField] < b[idField] ? -1 : 1));
  return rows.slice(0, 50).map(r => r[idField]);
}

// Exact set of traceIds via a terms agg; fails loudly if the agg is not exact.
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
      for (const h of j.hits) {
        if (typeof h.input !== 'string' || typeof h.output !== 'string') throw new Error(`span ${h.spanId} missing input/output`);
        bytes += h.input.length + h.output.length;
      }
      return { n: j.hits.length, bytes };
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
          if (v.n !== t.spans) { ok = false; note = `trace ${t.traceId}: got ${v.n} spans want ${t.spans}`; }
        }
        times.push(median(per));
      } else {
        const t0 = performance.now();
        const v = await q.run();
        times.push(performance.now() - t0);
        const [good, why] = q.check(v);
        if (!good) { ok = false; note = why; }
      }
    }
  } catch (e) { ok = false; note = `error: ${e.message}`; }
  if (q.perTrace && ok) note = `per run: median ms over ${truth.q4_traces.length} traces, each fetched with full input+output`;
  if (id === 'Q7' && ok) note = '3 round trips: terms agg (failed tool_call traceIds) -> terms agg (model filter + traceId IN set) -> newest 50 roots';
  if ((id === 'Q2' || id === 'Q5') && ok) note = 'sort startedAt desc in engine; id tie-break in client (Quickwit cannot sort on text fields)';
  note = (note ? note + '. ' : '') + 'cold = 1st run after server restart, OS cache may be warm';
  queries[id] = { ok, cold_ms: times[0] != null ? r1(times[0]) : null, warm_ms: times.slice(1).map(r1), median_warm_ms: times.length > 1 ? r1(median(times.slice(1))) : null, note };
  console.log(id, ok ? 'ok' : 'FAIL', queries[id].cold_ms, queries[id].median_warm_ms, note);
}

const out = {
  engine: 'quickwit', variant, profile, version: '0.9.3',
  settings: ingest.settings,
  ingest_seconds: ingest.ingest_seconds,
  ingest_spans_per_sec: Math.round(truth.spans / ingest.ingest_seconds),
  disk_bytes: ingest.disk_bytes, raw_bytes: truth.bytes,
  splits: ingest.splits, server_ready_seconds: ingest.server_ready_seconds,
  queries,
};
fs.mkdirSync(`${ROOT}results`, { recursive: true });
fs.writeFileSync(`${ROOT}results/quickwit-${variant}-${profile}.json`, JSON.stringify(out, null, 1));
console.log(`wrote results/quickwit-${variant}-${profile}.json`);
