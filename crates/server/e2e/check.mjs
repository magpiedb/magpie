// What a running magpie-server holds after replay.mjs sent a benchmark data set, read through its HTTP API.
//
//   node check.mjs --data <data/profile> [--runs 101] [--export 1] [--wait 600] [--label <name>]
//
// 1. Waits (up to --wait seconds) until POST /v1/count says truth.spans, and prints how long that took.
// 2. The 8 queries of bench/SPEC.md, each --runs times (run 1: cold, the rest: warm), every answer checked against
//    truth.json OUTSIDE the clock. Q4 is timed per trace (GET /v1/traces/:id) and checks all 14 fields of every span
//    against the data as the GenAI mapping makes it (mapping.mjs). Times: the round trip a client sees (TLS, JSON
//    decoded), nearest-rank p50 and p99 of the warm runs.
// 3. With --export 1: POST /v1/export streams every span; each one is compared, all 14 fields, with the data. Counts:
//    equal, different, missing, not in the data, twice. So "every accepted span is there" is checked span by span.
// Prints one JSON line: counts, hashes and times. Never a text of the data. Exit 1 on any wrong answer.
// The server: MAGPIE_HTTP (default https://localhost:4318); the key: MAGPIE_READ_KEY; TLS: NODE_EXTRA_CA_CERTS.
import { createReadStream, readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { isDeepStrictEqual } from 'node:util';
import { createHash } from 'node:crypto';
import { expectedSpan, servedSpan, digest, changedByMapping } from './mapping.mjs';

const opt = {};
const argv = process.argv.slice(2);
for (let i = 0; i < argv.length; i += 2) opt[argv[i].replace(/^--/, '')] = argv[i + 1];
const http = process.env.MAGPIE_HTTP ?? 'https://localhost:4318';
const data = opt.data;
const runs = Number(opt.runs ?? 101);
const truth = JSON.parse(readFileSync(`${data}/truth.json`, 'utf8'));
const headers = { authorization: `Bearer ${process.env.MAGPIE_READ_KEY}` };
const problems = [];

async function post(path, body) {
  const r = await fetch(http + path, { method: 'POST', headers: { ...headers, 'content-type': 'application/json' }, body: JSON.stringify(body) });
  if (r.status !== 200) throw new Error(`${path} -> HTTP ${r.status}`);
  return r.json();
}
async function get(path) {
  const r = await fetch(http + path, { headers });
  if (r.status !== 200) throw new Error(`${path} -> HTTP ${r.status}`);
  return r.json();
}
const rank = (sorted, p) => sorted[Math.max(0, Math.ceil((p / 100) * sorted.length) - 1)];
const r3 = (x) => Math.round(x * 1000) / 1000;
const sha = (x) => createHash('sha256').update(JSON.stringify(x)).digest('hex').slice(0, 16);

// ---------- the data, as the server should hold it ----------
const q4ids = new Set(truth.q4_traces.map((t) => t.traceId));
const q4want = new Map(); // traceId -> Map(spanId -> expected span)
const want = opt.export === '1' ? new Map() : null; // traceId:spanId -> digest
const changed = { input: 0, output: 0, tokens: 0 };
let dataSpans = 0;
for await (const line of createInterface({ input: createReadStream(`${data}/spans.ndjson`), crlfDelay: Infinity })) {
  if (!line) continue;
  const id = line.slice(12, 44);
  if (!want && !q4ids.has(id)) continue;
  const s = JSON.parse(line);
  const e = expectedSpan(s);
  dataSpans++;
  if (want) {
    want.set(`${s.traceId}:${s.spanId}`, digest(e));
    const c = changedByMapping(s, e);
    for (const k of Object.keys(changed)) changed[k] += c[k] ? 1 : 0;
  }
  if (q4ids.has(id)) (q4want.get(id) ?? q4want.set(id, new Map()).get(id)).set(s.spanId, e);
}

// ---------- 1: all spans there ----------
const out = { label: opt.label ?? null, url: http };
{
  const t0 = performance.now();
  const limit = Number(opt.wait ?? 0) * 1000;
  let count = -1;
  for (;;) {
    try {
      count = (await post('/v1/count', {})).count;
    } catch (e) {
      count = -1;
    }
    if (count === truth.spans || performance.now() - t0 > limit) break;
    await new Promise((r) => setTimeout(r, 200));
  }
  out.count = count;
  out.countWantedFromTruth = truth.spans;
  out.waitedForCountMs = Math.round(performance.now() - t0);
  if (count !== truth.spans) problems.push(`count ${count}, truth ${truth.spans}`);
}

// ---------- 2: the 8 queries ----------
const { RARE: rare, COMMON: common, PHRASE: phrase } = truth.needles;
const { AGG_FROM: aggFrom, Q5_USER: q5User, Q7_MODEL: q7Model } = truth.params;
const Q = {
  Q1: [() => post('/v1/count', { filter: { text: { words: rare } } }), (a) => a.count, truth.q1_rare_spans],
  Q2: [() => post('/v1/search', { filter: { text: { words: common } }, sort: 'newest', limit: 50 }), (a) => a.spans.map((h) => h.spanId), truth.q2_newest50],
  Q3: [() => post('/v1/count', { filter: { text: { phrase } } }), (a) => a.count, truth.q3_phrase_spans],
  Q5: [() => post('/v1/traces/find', { filter: { userId: q5User }, limit: 50 }), (a) => a.traces.map((t) => t.traceId), truth.q5_newest50],
  Q6: [() => post('/v1/aggregate', { filter: { kind: 'model_generation', from: aggFrom }, groupBy: { field: 'model' }, metrics: ['totalTokens'] }),
    (a) => Object.fromEntries(a.rows.map((r) => [r.key ?? '(no model)', r.sums[0]])), truth.q6_tokens_by_model],
  Q7: [() => post('/v1/traces/find', { anySpan: [{ kind: 'tool_call', hasError: true }, { kind: 'model_generation', model: q7Model }], limit: 50 }),
    (a) => [a.count, a.traces.map((t) => t.traceId)], [truth.q7_traces, truth.q7_newest50]],
  Q8: [() => post('/v1/count', { filter: { text: { words: common }, kind: 'tool_call', from: aggFrom } }), (a) => a.count, truth.q8_spans],
};
out.queries = {};
const timing = (ms) => {
  const warm = ms.slice(1).sort((a, b) => a - b);
  return { runs: ms.length, coldMs: r3(ms[0]), warmP50Ms: r3(rank(warm, 50)), warmP99Ms: r3(rank(warm, 99)), warmMaxMs: r3(warm.at(-1)) };
};
for (const id of ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8']) {
  const ms = [];
  let right = 0, wrong = 0, why = null;
  if (id === 'Q4') {
    for (let r = 0; r < runs; r++) {
      for (const t of truth.q4_traces) {
        const t0 = performance.now();
        const { spans } = await get(`/v1/traces/${t.traceId}`);
        ms.push(performance.now() - t0);
        const exp = q4want.get(t.traceId);
        let bad = spans.length !== t.spans || exp.size !== t.spans ? `trace ${t.traceId}: ${spans.length} spans, truth ${t.spans}` : null;
        const seen = new Set();
        for (const x of spans) {
          if (bad) break;
          const e = exp.get(x.spanId);
          if (!e || seen.has(x.spanId)) bad = `trace ${t.traceId}: a span not in the data or twice`;
          else if (digest(servedSpan(x)) !== digest(e)) bad = `trace ${t.traceId}: span ${x.spanId} differs from the data`;
          seen.add(x.spanId);
        }
        if (bad) {
          wrong++;
          why ??= bad;
        } else right++;
      }
    }
    out.queries.Q4 = { ...timing(ms), timedPer: 'trace', traces: truth.q4_traces.length, answersRight: right, answersWrong: wrong, why };
  } else {
    const [run, shape, expected] = Q[id];
    for (let r = 0; r < runs; r++) {
      const t0 = performance.now();
      const a = await run();
      ms.push(performance.now() - t0);
      const got = shape(a);
      if (isDeepStrictEqual(got, expected)) right++;
      else {
        wrong++;
        why ??= `answer hash ${sha(got)} != truth hash ${sha(expected)}`;
      }
    }
    out.queries[id] = { ...timing(ms), answersRight: right, answersWrong: wrong, why };
  }
  if (wrong) problems.push(`${id}: ${wrong} wrong answers (${why})`);
}

// ---------- 3: every span, all 14 fields ----------
if (want) {
  const t0 = performance.now();
  const r = await fetch(http + '/v1/export', { method: 'POST', headers: { ...headers, 'content-type': 'application/json' }, body: '{}' });
  if (r.status !== 200) throw new Error(`/v1/export -> HTTP ${r.status}`);
  const n = { exported: 0, equal: 0, different: 0, notInData: 0, twice: 0, missing: 0, bytes: 0 };
  const got = new Set();
  let buf = '';
  const dec = new TextDecoder();
  const take = (line) => {
    if (!line) return;
    n.bytes += Buffer.byteLength(line) + 1;
    n.exported++;
    const x = JSON.parse(line);
    const key = `${x.traceId}:${x.spanId}`;
    const d = want.get(key);
    if (d === undefined) n.notInData++;
    else if (got.has(key)) n.twice++;
    else if (digest(servedSpan(x)) === d) n.equal++;
    else n.different++;
    got.add(key);
  };
  for await (const chunk of r.body) {
    buf += dec.decode(chunk, { stream: true });
    let i;
    while ((i = buf.indexOf('\n')) >= 0) {
      take(buf.slice(0, i));
      buf = buf.slice(i + 1);
    }
  }
  take(buf);
  for (const k of want.keys()) if (!got.has(k)) n.missing++;
  const seconds = (performance.now() - t0) / 1000;
  out.export = { ...n, dataSpans, seconds: r3(seconds), spansPerSecond: Math.round(n.exported / seconds), mbPerSecond: r3(n.bytes / 1e6 / seconds), dataValuesChangedByTheMapping: changed };
  if (n.equal !== dataSpans || n.different || n.notInData || n.twice || n.missing) problems.push(`export: ${JSON.stringify(n)}`);
}

out.ok = problems.length === 0;
out.problems = problems;
console.log(JSON.stringify(out));
process.exit(out.ok ? 0 : 1);
