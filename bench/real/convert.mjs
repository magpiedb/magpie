// Real LLM traces -> the bench/SPEC.md format: same fields, needles and truth.json as bench/gen.mjs.
// usage (from the repo root): node bench/real/convert.mjs <swe-smith|wildchat|lmcache> <file.parquet>...
// writes data/real-<name>/spans.ndjson + truth.json. lmcache writes two data sets from the same rows: real-lmcache
// (each model call holds its whole message list, as recorded) and real-lmcache-new (only the new messages).
// See bench/real/README.md.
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
  'swe-smith': { row: r => writeTrace(sweSmith(r)), columns: ['messages', 'model'], dataset: 'SWE-bench/SWE-smith-trajectories', revision: '08e109b4a59eaeebf80e4675cd125d42e7ac99a4' },
  wildchat: { row: r => writeTrace(wildchat(r)), columns: ['model', 'conversation', 'language', 'timestamp'], dataset: 'allenai/WildChat-1M', revision: '7d6490e462285cf85d91eabea0f9a954fbddcd1f' },
  lmcache: { row: lmcache, columns: ['session_id', 'model', 'input', 'pre_gap', 'output_length'], dataset: 'sammshen/lmcache-agentic-traces', revision: '6e043b9e89865df3aec19fd5679286b683bfd70e',
    profiles: ['real-lmcache', 'real-lmcache-new'],
    stats: { sessions: {}, modelCalls: {}, callsWithOutput: 0, callsWithoutOutput: { lastCallOfItsSession: 0, replyNotInALaterInput: 0 },
      callsThatDoNotExtendTheCallBefore: 0, toolSpans: { functionCalls: 0, textBlocks: 0 }, toolErrors: 0, messages: 0, messageBytes: 0, longestGapSeconds: 0 } },
};
const S = SOURCES[name];
if (!S || !files.length) throw new Error(`usage: convert.mjs <${Object.keys(SOURCES).join('|')}> <file.parquet>...`);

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

const stats = S.stats ?? { unmatchedToolResults: 0, rowsWithoutModelTurn: 0, toolErrors: 0, missingTimestamp: 0, sourceLanguage: {} };
const top = (arr, item) => {
  arr.push(item);
  arr.sort((a, b) => b.ts - a.ts || (a.id < b.id ? -1 : 1));
  if (arr.length > 50) arr.length = 50;
};
// One data set on disk: data/<profile>/spans.ndjson, and what its truth.json needs.
function sink(profile) {
  const dir = path.join('data', profile);
  fs.mkdirSync(dir, { recursive: true });
  return {
    dir, out: fs.createWriteStream(path.join(dir, 'spans.ndjson'), { highWaterMark: 8 << 20 }),
    truth: {
      profile, spans: 0, traces: 0, bytes: 0,
      source: { dataset: S.dataset, revision: S.revision, files: files.map(f => path.basename(f)) },
      needles: { RARE, COMMON, PHRASE, DECOY }, params: {},
      q1_rare_spans: 0, q2_common_spans: 0, q2_newest50: [], q3_phrase_spans: 0,
      q4_traces: [], q5_newest50: [], q6_tokens_by_model: {}, q7_traces: 0, q7_newest50: [], q8_spans: 0,
    },
    // Kept for the end, when END (and so AGG_FROM) is known.
    gens: [], commonTools: [], traceList: [], spanBytes: [], byModel: {}, byUser: {}, maxEnd: -Infinity,
  };
}
const SINKS = (S.profiles ?? [`real-${name}`]).map(sink);
let realTimes = false;

const write = (out, line) => new Promise(res => (out.write(line) ? res() : out.once('drain', res)));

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
  stats.toolErrors += spans.filter(sp => sp.error != null).length;
  await emit(SINKS[0], traceId, userId, model, spans, hasToolError);
}

// Writes the spans of one trace (the root span first) to a data set and counts them for its truth.
async function emit(k, traceId, userId, model, spans, hasToolError) {
  const truth = k.truth;
  let traceBytes = 0;
  for (const sp of spans) {
    // U+2028/U+2029 are legal in JSON, but Node's readline (used by several harnesses) splits lines on them.
    // The \u escape decodes to the same text.
    const line = JSON.stringify({ traceId, userId, ...sp }).replace(/[\u2028\u2029]/g, c => `\\u${c.charCodeAt(0).toString(16)}`) + '\n';
    await write(k.out, line);
    const b = Buffer.byteLength(line);
    truth.spans++; truth.bytes += b; traceBytes += b;
    k.spanBytes.push(b);
    k.maxEnd = Math.max(k.maxEnd, sp.endedAt);
    // Truth from the written text, with the store's word rules: a planted tool result is copied into the next LLM input.
    const wi = words(sp.input), wo = words(sp.output);
    if (wi.includes(RARE) || wo.includes(RARE)) truth.q1_rare_spans++;
    if (hasPhrase(wi) || hasPhrase(wo)) truth.q3_phrase_spans++;
    if (wi.includes(COMMON) || wo.includes(COMMON)) {
      truth.q2_common_spans++;
      top(truth.q2_newest50, { id: sp.spanId, ts: sp.startedAt });
      if (sp.spanType === 'tool_call') k.commonTools.push(sp.startedAt);
    }
    if (sp.spanType === 'model_generation') k.gens.push([sp.startedAt, sp.model, sp.inputTokens + sp.outputTokens]);
  }
  truth.traces++;
  const root = spans[0];
  const u = (k.byUser[userId] ??= { traces: 0, newest: [] });
  u.traces++;
  top(u.newest, { id: traceId, ts: root.startedAt });
  const m = (k.byModel[model] ??= { traces: 0, errTraces: 0, newest: [] });
  m.traces++;
  if (hasToolError) { m.errTraces++; top(m.newest, { id: traceId, ts: root.startedAt }); }
  k.traceList.push({ traceId, spans: spans.length, bytes: traceBytes });
}

// LMCache agentic traces: one row = one model call with its WHOLE message list (`input`), the seconds since the reply
// before (`pre_gap`) and the tokens of its reply (`output_length`). The rows of a session are together, in call order.
// The reply text is not a field: it is the assistant message that a later call has right after this call's messages.
// OpenHands without function calling gives a tool result as a user message that starts with this line; the call is
// the <function=...> block of the reply before it.
const RESULT = /^EXECUTION RESULT of \[([\w.-]+)\]:\n/;
const EDITOR_ERROR = /^ERROR:\n\s*(\S.*)/; // how the OpenHands file editor says that it refused a call
const closed = new Set();
let session = [];
async function lmcache(row) {
  if (session.length && row?.session_id !== session[0].session_id) {
    closed.add(session[0].session_id);
    await lmcacheTrace(session.splice(0));
  }
  if (!row) return;
  if (closed.has(row.session_id)) throw new Error(`the rows of session ${row.session_id} are not together: give the files in order`);
  session.push(row);
}

async function lmcacheTrace(rows) {
  const model = rows[0].model, source = rows[0].session_id.split('__')[0];
  if (rows.some(r => r.model !== model)) throw new Error(`two models in session ${rows[0].session_id}`);
  clean(model);
  const traceId = hex(32), userId = USERS[int(0, USERS.length - 1)], rootId = hex(16);
  // Each different message of the session once, with the text that every span uses for it: a needle that is planted
  // in a reply or a tool result is then also in every later input that holds the message, as a tracer would record it.
  const ids = new Map(), msgs = [], fn = new Map();
  const seen = m => {
    const key = `${m.role}\0${m.tool_call_id ?? ''}\0${m.name ?? ''}\0${m.content}\0${JSON.stringify(m.tool_calls ?? '')}`;
    let id = ids.get(key);
    if (id !== undefined) return id;
    const calls = m.tool_calls ?? [];
    for (const c of calls) fn.set(c.id, c.function.name);
    const result = m.role === 'tool' ? [m.content, fn.get(m.tool_call_id)] : m.role === 'user' ? RESULT.exec(m.content) : null;
    const head = m.role === 'tool' ? `tool ${result[1] ?? ''} ${m.tool_call_id}: ` : `${m.role}: `;
    const raw = m.content + calls.map(c => `\n[tool_call ${c.function.name} ${c.id}] ${c.function.arguments}`).join('');
    clean(head + raw);
    const text = m.role === 'assistant' || result ? plant(raw) : raw;
    stats.messages++;
    stats.messageBytes += Buffer.byteLength(raw);
    ids.set(key, id = msgs.length);
    msgs.push({ role: m.role, text, line: head + text, calls, callId: m.tool_call_id, content: m.content,
      tool: result?.[1], error: result ? EDITOR_ERROR.exec(m.content.slice(m.role === 'tool' ? 0 : result[0].length))?.[1].trim().slice(0, 300) ?? null : null });
    return id;
  };
  const R = rows.map(r => r.input.map(seen));
  const common = (a, b) => { let k = 0; while (k < a.length && k < b.length && a[k] === b[k]) k++; return k; };
  // The reply of call n is in `later[n]`, the first later call that has all messages of call n and then an assistant message.
  const later = R.map((a, n) => {
    for (let m = n + 1; m < R.length; m++) if (R[m].length > a.length && common(a, R[m]) === a.length) return msgs[R[m][a.length]].role === 'assistant' ? m : -1;
    return -1;
  });
  // Times: the start of the session is made up; the gap before each call is real; the length of a call is made up
  // (30 ms per token of its reply, as for WildChat).
  const start = [], end = [];
  rows.forEach((r, n) => {
    start[n] = (n ? end[n - 1] : END_SYNTH - Math.floor(rnd() * WINDOW)) + Math.round(r.pre_gap * 1000);
    end[n] = start[n] + Math.min(Math.max(Number(r.output_length) * 30, 300), 120_000);
    stats.longestGapSeconds = Math.max(stats.longestGapSeconds, r.pre_gap);
  });
  const whole = [], fresh = []; // the same spans twice: only the input of the model calls is different
  let hasToolError = false;
  R.forEach((a, n) => {
    // The call that this one goes on from: the earlier call with the most messages in common (the last such call).
    let base = -1, had = 0;
    for (let p = 0; p < n; p++) { const k = common(R[p], a); if (k && k >= had) [base, had] = [p, k]; }
    if (n && !(base === n - 1 && had === R[base].length)) stats.callsThatDoNotExtendTheCallBefore++;
    // New messages: what that call did not have. Its own reply is its output, so it is not new.
    const isReplyOfBase = base >= 0 && had === R[base].length && later[base] >= 0 && R[later[base]][had] === a[had];
    const reply = later[n] < 0 ? null : msgs[R[later[n]][a.length]];
    if (reply) stats.callsWithOutput++;
    else stats.callsWithoutOutput[n === R.length - 1 ? 'lastCallOfItsSession' : 'replyNotInALaterInput']++;
    const input = a.map(i => msgs[i].line).join('\n');
    const span = { spanId: hex(16), parentSpanId: rootId, name: `llm: ${model}`, spanType: 'model_generation', model,
      startedAt: start[n], endedAt: end[n], inputTokens: Math.round(input.length / 4), outputTokens: Number(rows[n].output_length), error: null };
    whole.push({ ...span, input, output: reply?.text ?? '' });
    fresh.push({ ...span, input: a.slice(had + isReplyOfBase).map(i => msgs[i].line).join('\n'), output: reply?.text ?? '' });
    if (!reply) return;
    // One tool span per call of the reply whose result is in the data. It runs in the real gap after the reply.
    const after = R[later[n]].slice(a.length + 1).map(i => msgs[i]);
    const block = [...reply.content.matchAll(FN_BLOCK)];
    const tools = reply.calls.length
      ? reply.calls.map(c => [c.function.name, c.function.arguments, after.find(m => m.role === 'tool' && m.callId === c.id)])
      : block.length === 1 && after[0]?.role === 'user' && after[0].tool === block[0][1] ? [[block[0][1], block[0][0], after[0]]] : [];
    for (const [tool, args, result] of tools) {
      if (!result) continue;
      stats.toolSpans[reply.calls.length ? 'functionCalls' : 'textBlocks']++;
      if (result.error != null) { hasToolError = true; stats.toolErrors++; }
      const t = { spanId: hex(16), parentSpanId: rootId, name: `tool: ${tool}`, spanType: 'tool_call', model: null,
        startedAt: end[n], endedAt: start[later[n]], inputTokens: 0, outputTokens: 0, error: result.error, input: args, output: result.text };
      whole.push(t);
      fresh.push(t);
    }
  });
  stats.sessions[source] = (stats.sessions[source] ?? 0) + 1;
  stats.modelCalls[source] = (stats.modelCalls[source] ?? 0) + rows.length;
  const firstUser = msgs.find(m => m.role === 'user');
  // The answer of a run is not in the data when the reply of its last call is not: the root output is then empty.
  const root = { spanId: rootId, parentSpanId: null, name: 'agent run', spanType: 'agent_run', model: null,
    startedAt: start[0], endedAt: end.at(-1), inputTokens: 0, outputTokens: 0, error: null,
    input: firstUser ? `user: ${firstUser.text}` : '', output: cut(whole.findLast(s => s.spanType === 'model_generation').output, 400) };
  await emit(SINKS[0], traceId, userId, model, [root, ...whole], hasToolError);
  await emit(SINKS[1], traceId, userId, model, [root, ...fresh], hasToolError);
}

for (const f of files) {
  const file = await asyncBufferFromFile(f);
  const metadata = await parquetMetadataAsync(file);
  let at = 0;
  for (const g of metadata.row_groups) { // one row group at a time keeps memory small
    const n = Number(g.num_rows);
    const rows = await parquetReadObjects({ file, metadata, columns: S.columns, rowStart: at, rowEnd: at + n });
    at += n;
    for (const row of rows) await S.row(row);
  }
  const t = SINKS[0].truth;
  console.error(`${path.basename(f)}: ${t.traces} traces, ${t.spans} spans, ${(t.bytes / 1e9).toFixed(2)} GB so far`);
}
if (name === 'lmcache') await lmcache(null); // the last session

for (const { dir, out, truth, gens, commonTools, traceList, spanBytes, byModel, byUser, maxEnd } of SINKS) {
  await new Promise(res => out.end(res));
  // Times: synthetic data ends at END like gen.mjs; real data ends at its last span. Q6 and Q8 cover the last 7 days.
  const END = realTimes ? maxEnd : END_SYNTH;
  const AGG_FROM = END - 7 * DAY;
  const most = o => Object.entries(o).sort((a, b) => b[1].traces - a[1].traces || (a[0] < b[0] ? -1 : 1))[0][0];
  // Q7 model: the model with the most traces.
  const Q7_MODEL = most(byModel);
  // Q5 user: user_7 as in gen.mjs. A small data set can have no trace of that user: then the user with the most traces.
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
  truth.convert = stats;
  fs.writeFileSync(path.join(dir, 'truth.json'), JSON.stringify(truth, null, 1));
  console.log(JSON.stringify({ profile: truth.profile, spans: truth.spans, traces: truth.traces, GB: +(truth.bytes / 1e9).toFixed(2),
    spanBytes: truth.spanBytes, q1: truth.q1_rare_spans, q2: truth.q2_common_spans, q3: truth.q3_phrase_spans, q7: truth.q7_traces, q8: truth.q8_spans, ...stats }));
}
