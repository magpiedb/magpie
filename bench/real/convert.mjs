// Real LLM traces -> the bench/SPEC.md format: same fields, needles and truth.json as bench/gen.mjs.
// usage (from the repo root): node bench/real/convert.mjs <swe-smith|wildchat> <file.parquet>...
// writes data/real-<name>/spans.ndjson + truth.json. See bench/real/README.md.
import fs from 'node:fs';
import path from 'node:path';
import { asyncBufferFromFile, parquetMetadataAsync, parquetReadObjects } from 'hyparquet';

const [name, ...files] = process.argv.slice(2);

const text = c => (typeof c === 'string' ? c : (c ?? []).map(p => p.text ?? '').join(''));
// SWE-agent without function calling writes the call into its reply: <function=bash><parameter=...>...</function>
const FN_BLOCK = /<function=([\w.-]+)>[\s\S]*?<\/function>/g;
// Observations where the tool itself failed (editor refused, command timed out). A failing test is not a tool error.
const TOOL_ERROR = /^(No replacement was performed|Invalid `|File already exists at: |The path \S+ does not exist|Parameter `\w+` is required|The command .* was cancelled because it took more than)/;

// One row -> { model, events }. Events: msg (system/user text), model (one reply), tool (one call + its result).
function sweSmith(row) {
  const events = [];
  let open = []; // calls of the last reply that wait for a result
  for (const m of JSON.parse(row.messages)) {
    const t = text(m.content);
    if (m.role === 'assistant') {
      const calls = (m.tool_calls ?? []).map(c => ({ id: c.id, name: c.function.name, input: c.function.arguments }));
      open = calls.length ? calls : [...t.matchAll(FN_BLOCK)].map(x => ({ name: x[1], input: x[0] }));
      events.push({ type: 'model', output: t + calls.map(c => `\n[tool_call ${c.name}] ${c.input}`).join('') });
    } else if (m.role === 'tool' || (m.role === 'user' && open.length && t.startsWith('OBSERVATION:'))) {
      const i = m.tool_call_ids ? open.findIndex(c => m.tool_call_ids.includes(c.id)) : 0;
      const call = open.splice(Math.max(i, 0), 1)[0];
      if (!call) { stats.unmatchedToolResults++; events.push({ type: 'msg', role: m.role, text: t }); continue; }
      const obs = t.replace(/^OBSERVATION:\s*/, '');
      events.push({ type: 'tool', name: call.name, input: call.input, output: t,
        error: TOOL_ERROR.test(obs) ? obs.split('\n')[0].trim().slice(0, 300) : null });
    } else events.push({ type: 'msg', role: m.role, text: t });
  }
  return { model: row.model, events };
}

function wildchat(row) {
  stats.sourceLanguage[row.language] = (stats.sourceLanguage[row.language] ?? 0) + 1; // the data set's own label
  const events = row.conversation.map(c => c.role === 'assistant'
    ? { type: 'model', output: c.content, ts: c.timestamp?.getTime() ?? (stats.missingTimestamp++, row.timestamp.getTime()) }
    : { type: 'msg', role: c.role, text: c.content });
  return { model: row.model, events };
}

const SOURCES = {
  'swe-smith': { read: sweSmith, columns: ['messages', 'model'], dataset: 'SWE-bench/SWE-smith-trajectories', revision: '08e109b4a59eaeebf80e4675cd125d42e7ac99a4' },
  wildchat: { read: wildchat, columns: ['model', 'conversation', 'language', 'timestamp'], dataset: 'allenai/WildChat-1M', revision: '7d6490e462285cf85d91eabea0f9a954fbddcd1f' },
};
const S = SOURCES[name];
if (!S || !files.length) throw new Error(`usage: convert.mjs <${Object.keys(SOURCES).join('|')}> <file.parquet>...`);
const outDir = path.join('data', `real-${name}`);
fs.mkdirSync(outDir, { recursive: true });

// Same PRNG, users and needles as bench/gen.mjs.
let seed = 0x9e3779b9;
const rnd = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (a, b) => a + Math.floor(rnd() * (b - a + 1));
const hex = n => Array.from({ length: n }, () => Math.floor(rnd() * 16).toString(16)).join('');
const USERS = Array.from({ length: 500 }, (_, i) => `user_${i}`);
const RARE = 'zqrareword', COMMON = 'zqcommonword', PHRASE = 'zqalpha zqbeta zqgamma', DECOY = 'zqgamma zqbeta zqalpha';
const NEEDLE_WORDS = ['zqrareword', 'zqcommonword', 'zqalpha', 'zqbeta', 'zqgamma'];
const END_SYNTH = Date.UTC(2026, 10, 1), WINDOW = 30 * 86_400_000, DAY = 86_400_000;
const Q5_USER = 'user_7';

function plant(s) {
  const r = rnd();
  if (r < 1 / 20_000) return `${s} ${RARE}`;
  if (r < 1 / 20_000 + 1 / 100) return `${s} ${COMMON}`;
  if (r < 1 / 20_000 + 1 / 100 + 1 / 5_000) return `${s} ${PHRASE}`;
  if (r < 1 / 20_000 + 1 / 100 + 2 / 5_000) return `${s} ${DECOY}`;
  return s;
}
// The needles must not be in the real text, so every hit is one we planted.
function clean(s) {
  if (s && /zq/i.test(s)) for (const w of NEEDLE_WORDS) if (s.toLowerCase().includes(w)) throw new Error(`needle ${w} is in the real text: pick other needles`);
}
// The word rules of crates/core/src/tokenizer.rs that matter for the needles (Latin words between spaces): runs of
// letters and digits, each CJK character is one word, words of 256+ bytes are dropped but keep their position,
// lowercase. Not copied here: pairs for Thai and Korean, marks, the three case rules (D37). Only text with "zq" can
// hold a needle.
const CJK = '\\u3040-\\u30FF\\u3400-\\u4DBF\\u4E00-\\u9FFF\\uF900-\\uFAFF\\u{20000}-\\u{2FA1F}';
const WORD = new RegExp(`[${CJK}]|(?:(?![${CJK}])[\\p{Alphabetic}\\p{N}])+`, 'gu');
const words = s => (/zq/i.test(s) ? Array.from(s.matchAll(WORD), m => (Buffer.byteLength(m[0]) < 256 ? m[0].toLowerCase() : null)) : []);
const PH = PHRASE.split(' ');
const hasPhrase = ws => ws.some((_, i) => PH.every((w, k) => ws[i + k] === w));
const cut = (s, n) => s.slice(0, n).toWellFormed(); // never split a surrogate pair (serde_json rejects a lone one)

const truth = {
  profile: `real-${name}`, spans: 0, traces: 0, bytes: 0,
  source: { dataset: S.dataset, revision: S.revision, files: files.map(f => path.basename(f)) },
  needles: { RARE, COMMON, PHRASE, DECOY }, params: {},
  q1_rare_spans: 0, q2_common_spans: 0, q2_newest50: [], q3_phrase_spans: 0,
  q4_traces: [], q5_newest50: [], q6_tokens_by_model: {}, q7_traces: 0, q7_newest50: [], q8_spans: 0,
};
const stats = { unmatchedToolResults: 0, rowsWithoutModelTurn: 0, toolErrors: 0, missingTimestamp: 0, sourceLanguage: {} };
const top = (arr, item) => {
  arr.push(item);
  arr.sort((a, b) => b.ts - a.ts || (a.id < b.id ? -1 : 1));
  if (arr.length > 50) arr.length = 50;
};
// Kept for the end, when END (and so AGG_FROM) is known.
const gens = [], commonTools = [], traceList = [], spanBytes = [], byModel = {};
let maxEnd = -Infinity, realTimes = false;

const out = fs.createWriteStream(path.join(outDir, 'spans.ndjson'), { highWaterMark: 8 << 20 });
const write = line => new Promise(res => (out.write(line) ? res() : out.once('drain', res)));

async function writeTrace({ model, events }) {
  if (!events.some(e => e.type === 'model')) return void stats.rowsWithoutModelTurn++;
  clean(model);
  const traceId = hex(32), userId = USERS[int(0, USERS.length - 1)], rootId = hex(16);
  // Real times when the data set has them (WildChat: when each reply arrived); else made up like gen.mjs.
  let clock = events.some(e => e.ts) ? null : END_SYNTH - Math.floor(rnd() * WINDOW);
  realTimes ||= clock === null;
  const spans = [];
  let pending = [], ctx = 0, hasToolError = false;
  for (const e of events) {
    for (const s of [e.text, e.output, e.input, e.name, e.error]) clean(s);
    if (e.type === 'msg') {
      const line = `${e.role}: ${e.text}`;
      pending.push(line);
      ctx += line.length + 1;
    } else if (e.type === 'model') {
      const output = plant(e.output), outTok = Math.round(output.length / 4);
      let startedAt, endedAt;
      if (e.ts) { // reply time minus a made-up generation time of 30 ms per output token
        startedAt = Math.max(clock ?? -Infinity, e.ts - Math.min(Math.max(outTok * 30, 300), 120_000));
        endedAt = Math.max(e.ts, startedAt);
      } else [startedAt, endedAt] = [clock, clock + int(300, 9000)];
      clock = endedAt;
      // input = the messages new to the model since its last reply; inputTokens = the whole context it saw (chars / 4)
      spans.push({ spanId: hex(16), parentSpanId: rootId, name: `llm: ${model}`, spanType: 'model_generation', model,
        startedAt, endedAt, inputTokens: Math.round(ctx / 4), outputTokens: outTok, error: null, input: pending.join('\n'), output });
      pending = [];
      ctx += output.length + 1;
    } else {
      const output = plant(e.output);
      const startedAt = clock, endedAt = (clock += int(20, 3000));
      hasToolError ||= e.error != null;
      spans.push({ spanId: hex(16), parentSpanId: rootId, name: `tool: ${e.name}`, spanType: 'tool_call', model: null,
        startedAt, endedAt, inputTokens: 0, outputTokens: 0, error: e.error, input: e.input, output });
      const line = `tool ${e.name}: ${output}`;
      pending.push(line);
      ctx += line.length + 1;
    }
  }
  const firstUser = events.find(e => e.type === 'msg' && e.role === 'user');
  spans.unshift({ spanId: rootId, parentSpanId: null, name: 'agent run', spanType: 'agent_run', model: null,
    startedAt: spans[0].startedAt, endedAt: clock, inputTokens: 0, outputTokens: 0, error: null,
    input: firstUser ? `user: ${firstUser.text}` : '', output: cut(spans.at(-1).output, 400) });

  let traceBytes = 0;
  for (const sp of spans) {
    // U+2028/U+2029 are legal in JSON, but Node's readline (used by several harnesses) splits lines on them.
    // The \u escape decodes to the same text.
    const line = JSON.stringify({ traceId, userId, ...sp }).replace(/[\u2028\u2029]/g, c => `\\u${c.charCodeAt(0).toString(16)}`) + '\n';
    await write(line);
    const b = Buffer.byteLength(line);
    truth.spans++; truth.bytes += b; traceBytes += b;
    spanBytes.push(b);
    maxEnd = Math.max(maxEnd, sp.endedAt);
    // Truth from the written text, with the store's word rules: a planted tool result is copied into the next LLM input.
    const wi = words(sp.input), wo = words(sp.output);
    if (wi.includes(RARE) || wo.includes(RARE)) truth.q1_rare_spans++;
    if (hasPhrase(wi) || hasPhrase(wo)) truth.q3_phrase_spans++;
    if (wi.includes(COMMON) || wo.includes(COMMON)) {
      truth.q2_common_spans++;
      top(truth.q2_newest50, { id: sp.spanId, ts: sp.startedAt });
      if (sp.spanType === 'tool_call') commonTools.push(sp.startedAt);
    }
    if (sp.spanType === 'model_generation') gens.push([sp.startedAt, sp.model, sp.inputTokens + sp.outputTokens]);
    if (sp.error != null) stats.toolErrors++;
  }
  truth.traces++;
  const root = spans[0];
  if (userId === Q5_USER) top(truth.q5_newest50, { id: traceId, ts: root.startedAt });
  const m = (byModel[model] ??= { traces: 0, errTraces: 0, newest: [] });
  m.traces++;
  if (hasToolError) { m.errTraces++; top(m.newest, { id: traceId, ts: root.startedAt }); }
  traceList.push({ traceId, spans: spans.length, bytes: traceBytes });
}

for (const f of files) {
  const file = await asyncBufferFromFile(f);
  const metadata = await parquetMetadataAsync(file);
  let at = 0;
  for (const g of metadata.row_groups) { // one row group at a time keeps memory small
    const n = Number(g.num_rows);
    const rows = await parquetReadObjects({ file, metadata, columns: S.columns, rowStart: at, rowEnd: at + n });
    at += n;
    for (const row of rows) await writeTrace(S.read(row));
  }
  console.error(`${path.basename(f)}: ${truth.traces} traces, ${truth.spans} spans, ${(truth.bytes / 1e9).toFixed(2)} GB so far`);
}
await new Promise(res => out.end(res));

// Times: synthetic data ends at END like gen.mjs; real data ends at its last span. Q6 and Q8 cover the last 7 days.
const END = realTimes ? maxEnd : END_SYNTH;
const AGG_FROM = END - 7 * DAY;
// Q7 model: the model with the most traces.
const Q7_MODEL = Object.entries(byModel).sort((a, b) => b[1].traces - a[1].traces || (a[0] < b[0] ? -1 : 1))[0][0];
truth.params = { AGG_FROM, END, Q5_USER, Q7_MODEL };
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
truth.convert = stats;
fs.writeFileSync(path.join(outDir, 'truth.json'), JSON.stringify(truth, null, 1));
console.log(JSON.stringify({ profile: truth.profile, spans: truth.spans, traces: truth.traces, GB: +(truth.bytes / 1e9).toFixed(2),
  spanBytes: truth.spanBytes, q1: truth.q1_rare_spans, q2: truth.q2_common_spans, q3: truth.q3_phrase_spans, q7: truth.q7_traces, q8: truth.q8_spans, ...stats }));
