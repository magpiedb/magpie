// Deterministic fake agent traces + ground truth for every benchmark query.
// usage: node bench/gen.mjs <profile> [outDir]   profiles: dev | small | heavy
import fs from 'node:fs';
import path from 'node:path';

const PROFILES = {
  // msgWords = words per message; steps = model calls per trace. LLM input = whole history, so it grows per step.
  dev: { traces: 150, msgWords: [20, 120], steps: [2, 6], boost: 40 }, // boost = more needles so tiny data still has hits
  small: { traces: 90_000, msgWords: [10, 60], steps: [2, 6] }, // matches measured local Mastra spans (~1 KB)
  heavy: { traces: 9_000, msgWords: [300, 1500], steps: [3, 10] }, // matches Braintrust's claim (~50 KB spans)
};
const profile = process.argv[2] ?? 'dev';
const P = PROFILES[profile];
if (!P) throw new Error(`unknown profile ${profile}`);
const outDir = process.argv[3] ?? path.join('data', profile);
fs.mkdirSync(outDir, { recursive: true });

let seed = 0x9e3779b9;
const rnd = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const int = (a, b) => a + Math.floor(rnd() * (b - a + 1));
const hex = n => Array.from({ length: n }, () => Math.floor(rnd() * 16).toString(16)).join('');

// Real English words, lowercase a-z only, so every engine's tokenizer agrees on word boundaries.
const VOCAB = fs
  .readFileSync('/usr/share/dict/words', 'utf8')
  .split('\n')
  .filter(w => /^[a-z]{3,12}$/.test(w))
  .slice(0, 60_000);
// Zipf-like: low ranks are picked far more often, like real text.
const word = () => VOCAB[Math.floor(VOCAB.length * Math.pow(rnd(), 3))];
const text = n => Array.from({ length: n }, word).join(' ');

const MODELS = ['gpt-6-luna', 'claude-opus-5-5', 'gemini-4-pro', 'gpt-6-mini'];
const TOOLS = ['search_docs', 'run_sql', 'send_email', 'fetch_url', 'read_file'];
const USERS = Array.from({ length: 500 }, (_, i) => `user_${i}`);
// Needles are not in VOCAB, so their true counts are exactly what we plant.
const RARE = 'zqrareword'; // ~1 in 20k spans
const COMMON = 'zqcommonword'; // ~1 in 100 spans
const PHRASE = 'zqalpha zqbeta zqgamma'; // exact phrase, ~1 in 5k spans
const DECOY = 'zqgamma zqbeta zqalpha'; // same words, wrong order: must NOT match the phrase

const END = Date.UTC(2026, 10, 1);
const WINDOW = 30 * 86_400_000;
const AGG_FROM = END - 7 * 86_400_000; // Q6 time window: last 7 days
const Q5_USER = 'user_7';
const Q7_MODEL = 'gpt-6-luna';

const truth = {
  profile, spans: 0, traces: P.traces, bytes: 0,
  needles: { RARE, COMMON, PHRASE, DECOY }, params: { AGG_FROM, END, Q5_USER, Q7_MODEL },
  q1_rare_spans: 0, q2_common_spans: 0, q2_newest50: [], q3_phrase_spans: 0,
  q4_traces: [], q5_newest50: [], q6_tokens_by_model: {}, q7_traces: 0, q7_newest50: [], q8_spans: 0,
  spanBytes: [],
};
const top = (arr, item, key) => {
  arr.push(item);
  arr.sort((a, b) => b[key] - a[key] || (a.id < b.id ? -1 : 1));
  if (arr.length > 50) arr.length = 50;
};

const out = fs.createWriteStream(path.join(outDir, 'spans.ndjson'), { highWaterMark: 8 << 20 });
const write = line => new Promise(res => (out.write(line) ? res() : out.once('drain', res)));

function plant(s) {
  const r = rnd() / (P.boost ?? 1);
  if (r < 1 / 20_000) return [`${s} ${RARE}`, 'rare'];
  if (r < 1 / 20_000 + 1 / 100) return [`${s} ${COMMON}`, 'common'];
  if (r < 1 / 20_000 + 1 / 100 + 1 / 5_000) return [`${s} ${PHRASE}`, 'phrase'];
  if (r < 1 / 20_000 + 1 / 100 + 2 / 5_000) return [`${s} ${DECOY}`, 'decoy'];
  return [s, null];
}

for (let t = 0; t < P.traces; t++) {
  const traceId = hex(32);
  const userId = USERS[int(0, USERS.length - 1)];
  const start = END - Math.floor(rnd() * WINDOW);
  const model = MODELS[int(0, MODELS.length - 1)];
  const rootId = hex(16);
  const spans = [];
  let clock = start;
  let history = `user: ${text(int(...P.msgWords))}`;
  let hasToolError = false;
  const steps = int(...P.steps);
  for (let s = 0; s < steps; s++) {
    const [reply, tag] = plant(text(int(...P.msgWords)));
    const inTok = Math.round(history.length / 4), outTok = Math.round(reply.length / 4);
    spans.push({ spanId: hex(16), parentSpanId: rootId, name: `llm: ${model}`, spanType: 'model_generation', model,
      startedAt: clock, endedAt: (clock += int(300, 9000)), inputTokens: inTok, outputTokens: outTok, error: null,
      input: history, output: reply, tag });
    history += `\nassistant: ${reply}`;
    for (let k = int(0, 2); k > 0; k--) {
      const tool = TOOLS[int(0, TOOLS.length - 1)];
      const failed = rnd() < 0.03;
      hasToolError ||= failed;
      const [result, ttag] = plant(text(int(...P.msgWords)));
      spans.push({ spanId: hex(16), parentSpanId: rootId, name: `tool: ${tool}`, spanType: 'tool_call', model: null,
        startedAt: clock, endedAt: (clock += int(20, 3000)), inputTokens: 0, outputTokens: 0,
        error: failed ? `ToolError: ${tool} timed out` : null, input: `{"query":"${text(int(3, 12))}"}`, output: result, tag: ttag });
      history += `\ntool ${tool}: ${result}`;
    }
  }
  spans.unshift({ spanId: rootId, parentSpanId: null, name: 'agent run', spanType: 'agent_run', model: null,
    startedAt: start, endedAt: clock, inputTokens: 0, outputTokens: 0, error: null,
    input: history.slice(0, history.indexOf('\n') >>> 0), output: spans.at(-1).output.slice(0, 400), tag: null });

  let traceBytes = 0;
  for (const sp of spans) {
    const { tag: _tag, ...row } = sp;
    const line = JSON.stringify({ traceId, userId, ...row }) + '\n';
    await write(line);
    truth.spans++; truth.bytes += line.length; traceBytes += line.length;
    if (truth.spanBytes.length < 200_000) truth.spanBytes.push(line.length);
    // Truth comes from the final text, not from where we planted: a planted reply is copied into later LLM inputs.
    const body = `${sp.input}\n${sp.output}`;
    if (body.includes(RARE)) truth.q1_rare_spans++;
    if (body.includes(PHRASE)) truth.q3_phrase_spans++;
    if (body.includes(COMMON)) {
      truth.q2_common_spans++;
      top(truth.q2_newest50, { id: sp.spanId, ts: sp.startedAt }, 'ts');
      if (sp.spanType === 'tool_call' && sp.startedAt >= AGG_FROM) truth.q8_spans++;
    }
    if (sp.spanType === 'model_generation' && sp.startedAt >= AGG_FROM) {
      truth.q6_tokens_by_model[sp.model] = (truth.q6_tokens_by_model[sp.model] ?? 0) + sp.inputTokens + sp.outputTokens;
    }
  }
  if (userId === Q5_USER) top(truth.q5_newest50, { id: traceId, ts: start }, 'ts');
  if (hasToolError && model === Q7_MODEL) { truth.q7_traces++; top(truth.q7_newest50, { id: traceId, ts: start }, 'ts'); }
  if (t % Math.ceil(P.traces / 20) === 0) truth.q4_traces.push({ traceId, spans: spans.length, bytes: traceBytes });
}
await new Promise(res => out.end(res));

const sorted = truth.spanBytes.sort((a, b) => a - b);
const pct = p => sorted[Math.floor(sorted.length * p)];
truth.spanBytes = { p50: pct(0.5), p90: pct(0.9), p99: pct(0.99), max: sorted.at(-1) };
for (const k of ['q2_newest50', 'q5_newest50', 'q7_newest50']) truth[k] = truth[k].map(x => x.id);
fs.writeFileSync(path.join(outDir, 'truth.json'), JSON.stringify(truth, null, 1));
console.log(JSON.stringify({ profile, spans: truth.spans, traces: truth.traces, GB: +(truth.bytes / 1e9).toFixed(2),
  spanBytes: truth.spanBytes, q1: truth.q1_rare_spans, q2: truth.q2_common_spans, q3: truth.q3_phrase_spans, q7: truth.q7_traces, q8: truth.q8_spans }));
