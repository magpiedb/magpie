// truth.json of a real data set from its spans.ndjson alone, with the rules of convert.mjs (bench/SPEC.md Q1..Q8).
// For a data set that is made from another one by a transform of its spans, as real-swe-smith-full-history is made
// from real-swe-smith (results/anu72-step3/full-history.py: the input of each model call becomes the whole context
// before it). convert.mjs computes its truth while it writes the spans; this script reads the spans back. It streams
// the file, one line at a time: real-swe-smith-full-history is 12.6 GB.
//
// usage: node bench/real/truth-from-spans.mjs <spans.ndjson> <base truth.json> <out truth.json> [profile]
//   base: the truth.json of the data set the spans come from. Taken from it, because the spans do not say them:
//   `source`, `convert` (the counts of the conversion) and `params.END` (made-up times end at 2026-11-01; real times at
//   the last span: convert.mjs knows which from the source rows). Everything else is computed from the lines.
//   profile: default the base's profile. When it differs, the truth gets a `derived` key that names the base.
// With the base's own spans and profile, the output is the base truth.json byte for byte (checked on the four
// real data sets: bench/real/README.md "Truth from the spans").
//
// The rules below are copies of convert.mjs (words, hasPhrase, top, emit, the end of the run). Keep them equal: the
// byte-for-byte check above is the test. Each trace must be together in the file with its root span first, as
// convert.mjs writes it.
import fs from 'node:fs';
import crypto from 'node:crypto';

const [file, baseFile, outFile, profileArg] = process.argv.slice(2);
if (!outFile) { console.error('usage: node bench/real/truth-from-spans.mjs <spans.ndjson> <base truth.json> <out truth.json> [profile]'); process.exit(2); }
const base = JSON.parse(fs.readFileSync(baseFile, 'utf8'));
const profile = profileArg ?? base.profile;
const { RARE, COMMON, PHRASE, DECOY } = base.needles;
const DAY = 86_400_000;
const Q5_USER = 'user_7';

// convert.mjs: the word rules of crates/core/src/tokenizer.rs that matter for the needles.
const CJK = '\\u3040-\\u30FF\\u3400-\\u4DBF\\u4E00-\\u9FFF\\uF900-\\uFAFF\\u{20000}-\\u{2FA1F}';
const WORD = new RegExp(`[${CJK}]|(?:(?![${CJK}])[\\p{Alphabetic}\\p{N}])+`, 'gu');
const words = s => (/zq/i.test(s) ? Array.from(s.matchAll(WORD), m => (Buffer.byteLength(m[0]) < 256 ? m[0].toLowerCase() : null)) : []);
const PH = PHRASE.split(' ');
const hasPhrase = ws => ws.some((_, i) => PH.every((w, k) => ws[i + k] === w));
const top = (arr, item) => {
  arr.push(item);
  arr.sort((a, b) => b.ts - a.ts || (a.id < b.id ? -1 : 1));
  if (arr.length > 50) arr.length = 50;
};

const truth = {
  profile, spans: 0, traces: 0, bytes: 0, source: base.source, needles: { RARE, COMMON, PHRASE, DECOY }, params: {},
  q1_rare_spans: 0, q2_common_spans: 0, q2_newest50: [], q3_phrase_spans: 0,
  q4_traces: [], q5_newest50: [], q6_tokens_by_model: {}, q7_traces: 0, q7_newest50: [], q8_spans: 0,
};
const gens = [], commonTools = [], traceList = [], spanBytes = [], byModel = {}, byUser = {};
let maxEnd = -Infinity;

// One trace: its spans (root first) and the byte length of each line with its '\n'. emit() of convert.mjs.
const done = new Set();
function emit(spans, lineBytes) {
  const root = spans[0], traceId = root.traceId, userId = root.userId;
  if (root.spanType !== 'agent_run') throw new Error(`trace ${traceId}: the first span is not the root`);
  if (done.has(traceId)) throw new Error(`trace ${traceId}: its spans are not together in the file`);
  done.add(traceId);
  const models = new Set(spans.filter(s => s.spanType === 'model_generation').map(s => s.model));
  if (models.size !== 1) throw new Error(`trace ${traceId}: ${models.size} models (convert.mjs writes one per trace)`);
  const [model] = models;
  let traceBytes = 0, hasToolError = false;
  spans.forEach((sp, i) => {
    if (sp.traceId !== traceId || sp.userId !== userId) throw new Error(`trace ${traceId}: a span of another trace or user`);
    const b = lineBytes[i];
    truth.spans++; truth.bytes += b; traceBytes += b;
    spanBytes.push(b);
    maxEnd = Math.max(maxEnd, sp.endedAt);
    const wi = words(sp.input ?? ''), wo = words(sp.output ?? '');
    if (wi.includes(RARE) || wo.includes(RARE)) truth.q1_rare_spans++;
    if (hasPhrase(wi) || hasPhrase(wo)) truth.q3_phrase_spans++;
    if (wi.includes(COMMON) || wo.includes(COMMON)) {
      truth.q2_common_spans++;
      top(truth.q2_newest50, { id: sp.spanId, ts: sp.startedAt });
      if (sp.spanType === 'tool_call') commonTools.push(sp.startedAt);
    }
    if (sp.spanType === 'model_generation') gens.push([sp.startedAt, sp.model, sp.inputTokens + sp.outputTokens]);
    // convert.mjs sets an error only on tool spans, and a trace has a tool error when one of them has it.
    if (sp.error != null) {
      if (sp.spanType !== 'tool_call') throw new Error(`trace ${traceId}: an error on a ${sp.spanType} span`);
      hasToolError = true;
    }
  });
  truth.traces++;
  const u = (byUser[userId] ??= { traces: 0, newest: [] });
  u.traces++;
  top(u.newest, { id: traceId, ts: root.startedAt });
  const m = (byModel[model] ??= { traces: 0, errTraces: 0, newest: [] });
  m.traces++;
  if (hasToolError) { m.errTraces++; top(m.newest, { id: traceId, ts: root.startedAt }); }
  traceList.push({ traceId, spans: spans.length, bytes: traceBytes });
}

// Lines split on '\n' only (a raw U+2028 inside a line is text, not a line end), as Rust's lines() and bench/q4-ref.mjs.
const hash = crypto.createHash('sha256');
let rest = Buffer.alloc(0), cur = [], curBytes = [], fileBytes = 0, lastByte = -1;
function line(buf) {
  if (buf.length === 0) throw new Error('an empty line in the file');
  const sp = JSON.parse(buf.toString('utf8'));
  if (cur.length && sp.traceId !== cur[0].traceId) { emit(cur, curBytes); cur = []; curBytes = []; }
  cur.push(sp);
  curBytes.push(buf.length + 1);
}
for await (const chunk of fs.createReadStream(file, { highWaterMark: 8 << 20 })) {
  hash.update(chunk);
  fileBytes += chunk.length;
  lastByte = chunk[chunk.length - 1];
  let data = rest.length ? Buffer.concat([rest, chunk]) : chunk, at = 0, nl;
  while ((nl = data.indexOf(10, at)) !== -1) { line(data.subarray(at, nl)); at = nl + 1; }
  rest = Buffer.from(data.subarray(at));
}
if (rest.length || lastByte !== 10) throw new Error('the file does not end with a line end');
if (cur.length) emit(cur, curBytes);

// The end of convert.mjs.
const END = base.params.END;
const AGG_FROM = END - 7 * DAY;
const most = o => Object.entries(o).sort((a, b) => b[1].traces - a[1].traces || (a[0] < b[0] ? -1 : 1))[0][0];
const Q7_MODEL = most(byModel);
const Q5 = byUser[Q5_USER] ? Q5_USER : most(byUser);
truth.params = { AGG_FROM, END, Q5_USER: Q5, Q7_MODEL };
truth.q5_newest50 = byUser[Q5].newest;
for (const [t, model, tok] of gens) if (t >= AGG_FROM) truth.q6_tokens_by_model[model] = (truth.q6_tokens_by_model[model] ?? 0) + tok;
truth.q8_spans = commonTools.filter(t => t >= AGG_FROM).length;
truth.q7_traces = byModel[Q7_MODEL].errTraces;
truth.q7_newest50 = byModel[Q7_MODEL].newest;
const every = Math.ceil(traceList.length / 20);
truth.q4_traces = traceList.filter((_, i) => i % every === 0);
const sorted = Float64Array.from(spanBytes).sort();
const pct = p => sorted[Math.floor(sorted.length * p)];
truth.spanBytes = { p50: pct(0.5), p90: pct(0.9), p99: pct(0.99), max: sorted.at(-1) };
for (const k of ['q2_newest50', 'q5_newest50', 'q7_newest50']) truth[k] = truth[k].map(x => x.id);
truth.models = Object.fromEntries(Object.entries(byModel).map(([k, v]) => [k, { traces: v.traces, tool_error_traces: v.errTraces }]));
truth.convert = base.convert;
if (profile !== base.profile) {
  truth.derived = { from: base.profile, truth: 'bench/real/truth-from-spans.mjs', spans_sha256: hash.digest('hex'), spans_bytes: fileBytes };
  console.error(`spans sha256 ${truth.derived.spans_sha256}`);
} else console.error(`spans sha256 ${hash.digest('hex')}`);
fs.writeFileSync(`${outFile}.tmp`, JSON.stringify(truth, null, 1));
fs.renameSync(`${outFile}.tmp`, outFile);
console.log(JSON.stringify({ profile, spans: truth.spans, traces: truth.traces, bytes: truth.bytes, q1: truth.q1_rare_spans,
  q2: truth.q2_common_spans, q3: truth.q3_phrase_spans, q5: truth.q5_newest50.length, q6_models: Object.keys(truth.q6_tokens_by_model).length,
  q7: truth.q7_traces, q8: truth.q8_spans }));
