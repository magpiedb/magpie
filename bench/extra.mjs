// Extra data and truth for the checks Q12..Q23 (bench/SPEC.md, ANU-47, ANU-60, ANU-71), made from a profile made by gen.mjs.
// usage: node bench/extra.mjs <profile> [dataDir]   (run after: node bench/gen.mjs <profile>)
// Reads data/<profile>/spans.ndjson and truth.json and never changes them. Writes data/<profile>/extra.ndjson (what a
// harness loads after the base load) and data/<profile>/truth-extra.json. Deterministic; own random seed, so the base
// stream of gen.mjs is not touched.
import fs from 'node:fs';
import path from 'node:path';

const profile = process.argv[2] ?? 'dev';
const dir = process.argv[3] ?? path.join('data', profile);
// Every ENRICH-th user (by number) sends sessions, environment, tags, attributes and cost: all spans of their traces are
// written again with these fields. dev: every user (tiny data).
const ENRICH = { dev: 1, small: 10, heavy: 10 }[profile];
if (!ENRICH) throw new Error(`unknown profile ${profile}`);
const base = JSON.parse(fs.readFileSync(path.join(dir, 'truth.json'), 'utf8'));
const { AGG_FROM: FROM, END: TO } = base.params;
const { RARE, COMMON, PHRASE, DECOY } = base.needles;

let seed = 0x2545f491; // not the seed of gen.mjs
const rnd = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (a, b) => a + Math.floor(rnd() * (b - a + 1));

const HOUR = 3_600_000, DAY = 86_400_000;
const PREVIEW = 100; // characters of a preview (the text is ASCII)
const ENVS = ['prod', 'prod', 'prod', 'staging', 'dev'];
const ENV = 'prod', TAG = 'beta', SCORE = 'quality', SCORE_BELOW = 0.3, PAGE = 50, PAGES = [1, 10, 100, 1000];
const LATE_ERROR = 'RateLimitError: 429 too many requests';
const MODEL = 'gpt-6-mini'; // Q20: traces with no span of this model
// nano-dollars per input / output token
const PRICES = { 'gpt-6-luna': [2500, 10000], 'claude-opus-5-5': [5000, 25000], 'gemini-4-pro': [1250, 10000], 'gpt-6-mini': [250, 2000] };
const costNanos = s => (s.spanType === 'model_generation' ? s.inputTokens * PRICES[s.model][0] + s.outputTokens * PRICES[s.model][1] : 0);
// Score values are (2k+1)/200: 0.005 .. 0.995. None is 0.3, so "< 0.3" and "<= 0.3" are the same set.
const scoreK = () => Math.min(99, Math.floor(100 * Math.sqrt(rnd()))); // more good scores than bad ones

// Q12: a string that occurs only inside longer words. Same word list and rule as gen.mjs.
const VOCAB = fs.readFileSync('/usr/share/dict/words', 'utf8').split('\n').filter(w => /^[a-z]{3,12}$/.test(w)).slice(0, 60_000);
// every other word in input/output: role names, tool names, the JSON key, the needles
const FIXED = ['user', 'assistant', 'tool', 'query', 'search', 'docs', 'run', 'sql', 'send', 'email', 'fetch', 'url', 'read', 'file',
  RARE, COMMON, ...PHRASE.split(' '), ...DECOY.split(' ')];
function pickSubstring() {
  // Not a prefix of any word: so not a word, and not the cut-off end of the root output (400 characters) either.
  const prefixes = new Set();
  for (const w of [...VOCAB, ...FIXED]) for (let i = 1; i <= w.length; i++) prefixes.add(w.slice(0, i));
  const N = VOCAB.length, L = 6, TARGET = 3e-5; // TARGET: chance that one drawn word contains it
  const cand = new Map(); // substring -> [chance per drawn word, words that contain it]
  VOCAB.forEach((w, r) => {
    const p = Math.cbrt((r + 1) / N) - Math.cbrt(r / N); // gen.mjs draws VOCAB[floor(N * u^3)]
    for (const s of new Set(Array.from({ length: Math.max(0, w.length - L) }, (_, i) => w.slice(i + 1, i + 1 + L)))) {
      if (prefixes.has(s)) continue;
      const c = cand.get(s) ?? [0, 0];
      cand.set(s, [c[0] + p, c[1] + 1]);
    }
  });
  let best = null;
  for (const [s, [p, n]] of cand) {
    if (n < 3) continue;
    const d = Math.abs(Math.log(p / TARGET));
    if (!best || d < best.d || (d === best.d && s < best.s)) best = { s, d, p, n };
  }
  return best;
}
const sub = pickSubstring();
const SUB = sub.s;
const wordRe = new RegExp(`(^|[^a-z0-9])${SUB}([^a-z0-9]|$)`);
// Q22, Q23: pages of 50 rows with previews (ANU-71). No random draw here: extra.ndjson stays the same file, byte for byte.
const commonRe = new RegExp(`(^|[^a-z0-9])${COMMON}([^a-z0-9]|$)`);
const flat = s => Buffer.from(s).toString(); // a copy: a slice of a long string keeps the whole string in memory
// The newest 50 rows [time, id, id2, input preview, output preview]: time descending, then id, then id2 ascending.
const newest2 = (a, b) => b[0] - a[0] || (a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : a[2] < b[2] ? -1 : a[2] > b[2] ? 1 : 0);
class Top50 {
  rows = [];
  add(time, id, id2, input, output) {
    this.rows.push([time, id, id2, flat(input.slice(0, PREVIEW)), flat(output.slice(0, PREVIEW))]);
    if (this.rows.length >= 200) this.cut();
  }
  cut() { this.rows = this.rows.sort(newest2).slice(0, 50); return this.rows; }
}
const q22 = new Top50(), q23 = new Top50();
let q22_spans = 0;

async function* lines(file) {
  let rest = '';
  for await (const chunk of fs.createReadStream(file, { encoding: 'utf8', highWaterMark: 8 << 20 })) {
    const parts = (rest + chunk).split('\n'); // not readline: it also splits on U+2028/2029
    rest = parts.pop();
    yield* parts;
  }
  if (rest) yield rest;
}
async function* traces(file) {
  let cur = [];
  for await (const l of lines(file)) {
    const s = JSON.parse(l);
    if (cur.length && cur[0].traceId !== s.traceId) { yield cur; cur = []; }
    cur.push(s);
  }
  if (cur.length) yield cur;
}

const out = fs.createWriteStream(path.join(dir, 'extra.ndjson'), { highWaterMark: 8 << 20 });
const write = line => new Promise(res => (out.write(line + '\n') ? res() : out.once('drain', res)));
const newest = (a, b) => b[0] - a[0] || (a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0); // [time, id]: time desc, id asc
const top50 = (rows, map = r => r[1]) => [...rows].sort(newest).slice(0, 50).map(map);

const stats = { lines: 0, span_lines: 0, late_span_lines: 0, score_lines: 0, score_overwrites: 0, enriched_traces: 0, enriched_users: new Set(), bytes: 0 };
const q12 = [], q14 = {}, q15 = [], q17 = [], q18 = new Map(), q19 = new Map(), q20 = [], q21 = new Map(), sessions = new Map(), scores = [], late = [];
// Q21: the model_generation spans of [FROM, TO), per hour and model. Every span counts; only enriched spans have a cost.
const cell21 = s => {
  if (s.spanType !== 'model_generation' || s.startedAt < FROM || s.startedAt >= TO) return null;
  const h = Math.floor(s.startedAt / HOUR) * HOUR, k = `${h}/${s.model}`;
  return q21.get(k) ?? q21.set(k, { h, model: s.model, n: 0, cost: 0, d: [] }).get(k);
};
let spans = 0, q12_word_spans = 0;

for await (const tr of traces(path.join(dir, 'spans.ndjson'))) {
  const root = tr[0]; // gen.mjs writes the root first
  if (root.parentSpanId !== null) throw new Error(`trace ${root.traceId}: first span is not the root`);
  const start = root.startedAt;
  q17.push([start, root.traceId]);
  q23.add(start, root.traceId, '', root.input, root.output);
  // Q20: [start, traceId, cost, failed, has a span of MODEL]. The cost and the late errors come below (enriched traces).
  const t20 = [start, root.traceId, 0, tr.some(s => s.error !== null), tr.some(s => s.model === MODEL)];
  q20.push(t20);
  let common = false;
  for (const s of tr) {
    spans++;
    if (s.input.includes(SUB) || s.output.includes(SUB)) {
      q12.push([s.startedAt, s.spanId]);
      if (wordRe.test(s.input) || wordRe.test(s.output)) q12_word_spans++;
    }
    if (s.spanType === 'model_generation' && s.startedAt >= FROM) (q14[s.model] ??= []).push(s.endedAt - s.startedAt);
    const c21 = cell21(s);
    if (c21) { c21.n++; c21.d.push(s.endedAt - s.startedAt); }
    common ||= `${s.input}\n${s.output}`.includes(COMMON);
    // The texts and the start of a span are the same in its extra line, so the base span gives the row.
    if (commonRe.test(s.input) || commonRe.test(s.output)) { q22_spans++; q22.add(s.startedAt, s.spanId, s.traceId, s.input, s.output); }
  }
  // Random draws per trace, always in this order: score, then (enriched traces only) environment, tags, late errors.
  if (rnd() < 0.3) {
    const k1 = scoreK(), at1 = root.endedAt + Math.round(60_000 * 10 ** (rnd() * 3.6)); // 1 minute to 2.8 days late
    const sc = { traceId: root.traceId, start, k: k1, at: at1, first: [k1, at1] };
    if (rnd() < 0.2) { sc.k = scoreK(); sc.at = at1 + Math.round(60_000 * 10 ** (rnd() * 3)); sc.over = true; } // later: a new value
    scores.push(sc);
  }
  if (+root.userId.slice(5) % ENRICH !== 0) continue;
  stats.enriched_traces++;
  stats.enriched_users.add(root.userId);
  const environment = ENVS[int(0, ENVS.length - 1)];
  const tags = [...(rnd() < 0.3 ? [TAG] : []), ...(rnd() < 0.1 ? ['vip'] : [])];
  const sessionId = `s_${root.userId}_${Math.floor(start / DAY)}`; // one session per user and day
  let tokens = 0, cost = 0, errors = 0;
  for (const s of tr) {
    const isRoot = s === root;
    const e = { op: 'span', ...s, sessionId, environment, tags: isRoot ? tags : [], attributes: isRoot ? { env: environment } : null,
      cost: s.spanType === 'model_generation' ? costNanos(s) / 1e9 : null };
    await write(JSON.stringify(e));
    stats.span_lines++;
    let error = s.error;
    if (s.spanType === 'model_generation' && rnd() < 0.03) { // the end event comes late and says the call failed
      error = LATE_ERROR;
      late.push({ ...e, error });
    }
    tokens += s.inputTokens + s.outputTokens;
    cost += costNanos(s);
    errors += error !== null ? 1 : 0;
    if (s.spanType === 'model_generation' && s.startedAt >= FROM) q18.set(s.userId, (q18.get(s.userId) ?? 0) + costNanos(s));
    const c21 = cell21(s);
    if (c21) c21.cost += costNanos(s);
    if (environment === ENV && s.spanType === 'model_generation' && s.startedAt >= FROM && s.startedAt < TO) {
      const h = Math.floor(s.startedAt / HOUR) * HOUR;
      const r = q19.get(h) ?? [h, 0, 0, 0, 0];
      r[1]++; r[2] += error !== null ? 1 : 0; r[3] += s.inputTokens + s.outputTokens; r[4] += costNanos(s);
      q19.set(h, r);
    }
  }
  if (environment === ENV && tags.includes(TAG) && common) q15.push([start, root.traceId]);
  t20[2] = cost;
  t20[3] = errors > 0;
  const se = sessions.get(sessionId) ?? { id: sessionId, traces: 0, tokens: 0, cost: 0, errors: 0, first: null, last: null };
  se.traces++; se.tokens += tokens; se.cost += cost; se.errors += errors;
  const me = [start, root.traceId, root.input.slice(0, PREVIEW), root.output.slice(0, PREVIEW)];
  if (!se.first || start < se.first[0] || (start === se.first[0] && root.traceId < se.first[1])) se.first = me; // earliest trace
  if (!se.last || newest(me, se.last) < 0) se.last = me; // latest trace (start desc, id asc)
  sessions.set(sessionId, se);
}
if (spans !== base.spans) throw new Error(`read ${spans} spans, truth.json says ${base.spans}`);
if (q12_word_spans !== 0) throw new Error(`"${SUB}" is a whole word in ${q12_word_spans} spans: the substring rule is broken`);
for (const e of late) { await write(JSON.stringify(e)); stats.late_span_lines++; }
for (const sc of scores) await write(JSON.stringify({ op: 'score', traceId: sc.traceId, name: SCORE, value: (2 * sc.first[0] + 1) / 200, at: sc.first[1] }));
for (const sc of scores.filter(x => x.over)) {
  await write(JSON.stringify({ op: 'score', traceId: sc.traceId, name: SCORE, value: (2 * sc.k + 1) / 200, at: sc.at }));
  stats.score_overwrites++;
}
stats.score_lines = scores.length + stats.score_overwrites;
stats.lines = stats.span_lines + stats.late_span_lines + stats.score_lines;
await new Promise(res => out.end(res));
stats.bytes = fs.statSync(path.join(dir, 'extra.ndjson')).size;
stats.enriched_users = stats.enriched_users.size;

// nearest rank: the value at rank ceil(p/100 * n), 1-based, of the sorted values
const pct = (v, p) => v[Math.ceil((p / 100) * v.length) - 1];
const inRange = [...sessions.values()].filter(s => s.first[0] >= FROM && s.first[0] < TO);
const q16a = scores.filter(s => (2 * s.k + 1) / 200 < SCORE_BELOW).map(s => [s.start, s.traceId]);
// Q20: COST_MIN is the middle one of the trace costs that are not 0, so about half of the traces with a cost pass it.
const costs = q20.map(r => r[2]).filter(c => c > 0).sort((a, b) => a - b);
const COST_MIN = costs[Math.floor(costs.length / 2)];
if (!COST_MIN || !q20.some(r => r[4])) throw new Error('Q20 needs traces with a cost and traces of ' + MODEL);
const q20rows = q20.filter(r => !r[4] && (r[3] || r[2] >= COST_MIN));
const truth = {
  profile, spans, traces: q17.length,
  params: { SUBSTRING: SUB, FROM, TO, PREVIEW_CHARS: PREVIEW, ENV, TAG, WORD: COMMON, SCORE, SCORE_BELOW, PAGE_SIZE: PAGE, PAGES, HOUR_MS: HOUR, DAY_MS: DAY, PRICES_NANOS_PER_TOKEN: PRICES, COST_MIN, MODEL },
  extra: stats,
  q12_substring: { chance_per_word: sub.p, words_with_it: sub.n },
  q12_spans: q12.length, q12_newest50: top50(q12), q12_word_spans,
  q13_sessions: inRange.length,
  // [sessionId, start, traces, first input preview, last output preview, tokens, costNanos, errors]
  q13_newest50: inRange.map(s => [s.first[0], s.id, s]).sort(newest).slice(0, 50)
    .map(([, , s]) => [s.id, s.first[0], s.traces, s.first[2], s.last[3], s.tokens, s.cost, s.errors]),
  q14_duration_ms: Object.fromEntries(Object.keys(q14).sort().map(m => {
    const v = q14[m].sort((a, b) => a - b);
    return [m, { n: v.length, p50: pct(v, 50), p95: pct(v, 95), p99: pct(v, 99) }];
  })),
  q15_traces: q15.length, q15_newest50: top50(q15),
  q16a_traces: q16a.length, q16a_newest50: top50(q16a),
  // [day start, final scores whose time is in the day, average value or null]
  q16b_days: Array.from({ length: 7 }, (_, d) => {
    const a = FROM + d * DAY, in_ = scores.filter(s => s.at >= a && s.at < a + DAY);
    const halves = in_.reduce((x, s) => x + 2 * s.k + 1, 0); // exact: the sum of values times 200
    return [a, in_.length, in_.length ? halves / 200 / in_.length : null];
  }),
  q17_pages: Object.fromEntries(PAGES.map(p => [p, [...q17].sort(newest).slice((p - 1) * PAGE, p * PAGE).map(r => r[1])])),
  q18_top10: [...q18].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).slice(0, 10),
  q19_hours: [...q19.values()].sort((a, b) => a[0] - b[0]), // [hour start, spans, errors, tokens, costNanos]
  q20_traces: q20rows.length, q20_newest50: top50(q20rows),
  q20_parts: { failed: q20.filter(r => r[3]).length, cost_at_least: q20.filter(r => r[2] >= COST_MIN).length, with_model: q20.filter(r => r[4]).length },
  // [hour start, model, spans, costNanos, p95 of the duration]; the rank ceil(95 n / 100) in whole numbers
  q21_hours: [...q21.values()].sort((a, b) => a.h - b.h || (a.model < b.model ? -1 : 1))
    .map(c => [c.h, c.model, c.n, c.cost, c.d.sort((a, b) => a - b)[Math.floor((c.n * 95 + 99) / 100) - 1]]),
  // The spans with the word WORD: the count, and the 50 newest as [spanId, input preview, output preview]
  q22_spans, q22_newest50: q22.cut().map(r => [r[1], r[3], r[4]]),
  // The 50 newest traces as [traceId, input preview of the root span, output preview of the root span]
  q23_newest50: q23.cut().map(r => [r[1], r[3], r[4]]),
};
for (const v of [...sessions.values()].map(s => s.cost).concat(truth.q18_top10.map(r => r[1]), truth.q19_hours.map(r => r[4]), truth.q21_hours.map(r => r[3]), costs))
  if (!Number.isSafeInteger(v)) throw new Error('a cost sum is not exact in a JS number');
fs.writeFileSync(path.join(dir, 'truth-extra.json'), JSON.stringify(truth, null, 1));
console.log(JSON.stringify({ profile, substring: SUB, q12: truth.q12_spans, q13: truth.q13_sessions, q15: truth.q15_traces, q16a: truth.q16a_traces, q20: truth.q20_traces,
  q18_top: truth.q18_top10[0], q19_hours: truth.q19_hours.length, q21_rows: truth.q21_hours.length, extra: stats }));
