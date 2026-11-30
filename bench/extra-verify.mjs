// Checks data/<profile>/truth-extra.json the slow, obvious way, without the code of extra.mjs: loads spans.ndjson and
// then extra.ndjson as SPEC says a harness must (a span or score line replaces the one with the same key, in file order),
// then answers Q12..Q23 by full scans. usage: node bench/extra-verify.mjs <profile> [dataDir]. Exit 1 on a difference.
import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert/strict';

const profile = process.argv[2] ?? 'dev';
const dir = process.argv[3] ?? path.join('data', profile);
const T = JSON.parse(fs.readFileSync(path.join(dir, 'truth-extra.json'), 'utf8'));
const P = T.params;

async function* lines(file) {
  let rest = '';
  for await (const chunk of fs.createReadStream(file, { encoding: 'utf8', highWaterMark: 8 << 20 })) {
    const parts = (rest + chunk).split('\n');
    rest = parts.pop();
    yield* parts;
  }
  if (rest) yield rest;
}
// A stored span without its text: the words of the text are looked at once, here (runs of letters and digits).
// `flat`: a copy of a short piece of a long string. V8's `slice` keeps the whole long string alive, and then the
// heavy profile (4.8 GB of text) does not fit in Node's heap.
const flat = s => Buffer.from(s).toString();
const light = s => {
  const words = (s.input + ' ' + s.output).match(/[a-z0-9]+/g) ?? [];
  return { t: s.traceId, id: s.spanId, root: s.parentSpanId === null, user: s.userId, type: s.spanType, model: s.model, start: s.startedAt,
    end: s.endedAt, tok: s.inputTokens + s.outputTokens, err: s.error !== null && s.error !== undefined,
    sub: words.some(w => w.includes(P.SUBSTRING)), subWord: words.includes(P.SUBSTRING), word: words.includes(P.WORD),
    inPrev: flat(s.input.slice(0, P.PREVIEW_CHARS)), outPrev: flat(s.output.slice(0, P.PREVIEW_CHARS)),
    session: s.sessionId ?? null, env: s.environment ?? null, tags: s.tags ?? [], attrEnv: s.attributes?.env ?? null,
    cost: s.cost == null ? 0 : Math.round(s.cost * 1e9) };
};
const spans = new Map(), scores = new Map();
for await (const l of lines(path.join(dir, 'spans.ndjson'))) { const s = JSON.parse(l); spans.set(`${s.traceId}/${s.spanId}`, light(s)); }
for await (const l of lines(path.join(dir, 'extra.ndjson'))) {
  const o = JSON.parse(l);
  if (o.op === 'span') {
    assert.ok(spans.has(`${o.traceId}/${o.spanId}`), 'an extra span line must replace a base span');
    spans.set(`${o.traceId}/${o.spanId}`, light(o));
  } else if (o.op === 'score') scores.set(`${o.traceId}/${o.name}`, o);
  else throw new Error(`unknown op ${o.op}`);
}
const all = [...spans.values()];
const byTrace = new Map();
for (const s of all) (byTrace.get(s.t) ?? byTrace.set(s.t, []).get(s.t)).push(s);
const tr = [...byTrace].map(([id, sp]) => ({ id, sp, root: sp.find(s => s.root), start: Math.min(...sp.map(s => s.start)) }));
const cmp = (a, b) => b[0] - a[0] || (a[1] < b[1] ? -1 : a[1] > b[1] ? 1 : 0);
const newest = rows => rows.sort(cmp).map(r => r[1]);
const got = {};

const q12 = all.filter(s => s.sub);
got.q12_spans = q12.length;
got.q12_newest50 = newest(q12.map(s => [s.start, s.id])).slice(0, 50);
got.q12_word_spans = all.filter(s => s.subWord).length;

const sess = new Map();
for (const t of tr) if (t.root.session) (sess.get(t.root.session) ?? sess.set(t.root.session, []).get(t.root.session)).push(t);
const rows13 = [...sess].map(([id, ts]) => {
  const first = [...ts].sort((a, b) => a.start - b.start || (a.id < b.id ? -1 : 1))[0];
  const last = [...ts].sort((a, b) => cmp([a.start, a.id], [b.start, b.id]))[0];
  const sp = ts.flatMap(t => t.sp);
  return [id, first.start, ts.length, first.root.inPrev, last.root.outPrev, sp.reduce((x, s) => x + s.tok, 0), sp.reduce((x, s) => x + s.cost, 0), sp.filter(s => s.err).length];
}).filter(r => r[1] >= P.FROM && r[1] < P.TO);
got.q13_sessions = rows13.length;
got.q13_newest50 = rows13.sort((a, b) => cmp([a[1], a[0]], [b[1], b[0]])).slice(0, 50);

const d14 = {};
for (const s of all) if (s.type === 'model_generation' && s.start >= P.FROM) (d14[s.model] ??= []).push(s.end - s.start);
got.q14_duration_ms = {};
for (const m of Object.keys(d14).sort()) {
  const v = d14[m].sort((a, b) => a - b);
  const rank = p => v[Math.max(1, Math.ceil(v.length * p / 100)) - 1]; // nearest rank
  got.q14_duration_ms[m] = { n: v.length, p50: rank(50), p95: rank(95), p99: rank(99) };
}

const q15 = tr.filter(t => t.root.attrEnv === P.ENV && t.root.tags.includes(P.TAG) && t.sp.some(s => s.word));
got.q15_traces = q15.length;
got.q15_newest50 = newest(q15.map(t => [t.start, t.id])).slice(0, 50);

const start = new Map(tr.map(t => [t.id, t.start]));
const q16 = [...scores.values()].filter(s => s.name === P.SCORE && s.value < P.SCORE_BELOW);
got.q16a_traces = q16.length;
got.q16a_newest50 = newest(q16.map(s => [start.get(s.traceId), s.traceId])).slice(0, 50);
got.q16b_days = Array.from({ length: 7 }, (_, d) => {
  const a = P.FROM + d * P.DAY_MS, v = [...scores.values()].filter(s => s.at >= a && s.at < a + P.DAY_MS).map(s => s.value);
  return [a, v.length, v.length ? v.reduce((x, y) => x + y, 0) / v.length : null];
});

const list = newest(tr.map(t => [t.start, t.id]));
got.q17_pages = Object.fromEntries(P.PAGES.map(k => [k, list.slice((k - 1) * P.PAGE_SIZE, k * P.PAGE_SIZE)]));

const c18 = new Map();
for (const s of all) if (s.start >= P.FROM && s.cost > 0) c18.set(s.user, (c18.get(s.user) ?? 0) + s.cost);
got.q18_top10 = [...c18].sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1)).slice(0, 10);

const h19 = new Map();
for (const s of all) {
  if (s.env !== P.ENV || s.type !== 'model_generation' || s.start < P.FROM || s.start >= P.TO) continue;
  const h = s.start - (s.start % P.HOUR_MS), r = h19.get(h) ?? [h, 0, 0, 0, 0];
  r[1]++; r[2] += s.err ? 1 : 0; r[3] += s.tok; r[4] += s.cost;
  h19.set(h, r);
}
got.q19_hours = [...h19.values()].sort((a, b) => a[0] - b[0]);

const cost = t => t.sp.reduce((x, s) => x + s.cost, 0), failed = t => t.sp.some(s => s.err), withModel = t => t.sp.some(s => s.model === P.MODEL);
const q20 = tr.filter(t => !withModel(t) && (failed(t) || cost(t) >= P.COST_MIN));
got.q20_traces = q20.length;
got.q20_newest50 = newest(q20.map(t => [t.start, t.id])).slice(0, 50);
got.q20_parts = { failed: tr.filter(failed).length, cost_at_least: tr.filter(t => cost(t) >= P.COST_MIN).length, with_model: tr.filter(withModel).length };

// Q21: per hour and model, the spans, their cost, and the p95 of their durations (nearest rank: ceil(95 n / 100)).
const h21 = new Map();
for (const s of all) {
  if (s.type !== 'model_generation' || s.start < P.FROM || s.start >= P.TO) continue;
  const h = s.start - (s.start % P.HOUR_MS), k = JSON.stringify([h, s.model]);
  const r = h21.get(k) ?? h21.set(k, { h, model: s.model, cost: 0, d: [] }).get(k);
  r.cost += s.cost;
  r.d.push(s.end - s.start);
}
got.q21_hours = [...h21.values()].sort((a, b) => a.h - b.h || (a.model < b.model ? -1 : a.model > b.model ? 1 : 0)).map(r => {
  const v = r.d.sort((a, b) => a - b);
  return [r.h, r.model, v.length, r.cost, v[Math.max(1, Math.ceil(v.length * 95 / 100)) - 1]];
});

// Q22: the spans with the word WORD, the 50 newest (start descending, then spanId, then traceId) with their previews.
const q22 = all.filter(s => s.word);
got.q22_spans = q22.length;
got.q22_newest50 = q22.sort((a, b) => b.start - a.start || (a.id < b.id ? -1 : a.id > b.id ? 1 : a.t < b.t ? -1 : 1)).slice(0, 50).map(s => [s.id, s.inPrev, s.outPrev]);
// Q23: the 50 newest traces with the previews of their root spans.
got.q23_newest50 = [...tr].sort((a, b) => cmp([a.start, a.id], [b.start, b.id])).slice(0, 50).map(t => [t.id, t.root.inPrev, t.root.outPrev]);

let bad = 0;
for (const [k, v] of Object.entries(got)) {
  let ok = true;
  if (k === 'q16b_days') ok = v.every((r, i) => r[0] === T[k][i][0] && r[1] === T[k][i][1] && (r[2] === null ? T[k][i][2] === null : Math.abs(r[2] - T[k][i][2]) <= 1e-9));
  else ok = JSON.stringify(v) === JSON.stringify(T[k]);
  bad += ok ? 0 : 1;
  console.log(`${ok ? 'ok  ' : 'DIFF'} ${k}${ok ? '' : `\n  got  ${JSON.stringify(v).slice(0, 300)}\n  want ${JSON.stringify(T[k]).slice(0, 300)}`}`);
}
console.log(`${profile}: ${spans.size} spans, ${scores.size} scores; ${bad ? `${bad} DIFFERENT` : 'truth-extra.json == brute force'}`);
process.exit(bad ? 1 : 0);
