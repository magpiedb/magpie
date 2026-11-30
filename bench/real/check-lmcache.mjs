// Checks data/real-lmcache and data/real-lmcache-new against the raw rows, with rules written a second time here.
// usage (from the repo root): node bench/real/check-lmcache.mjs data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet
// Prints counts; exit 1 when a check fails. It reads all spans, so it needs about as long as the conversion.
import fs from 'node:fs';
import readline from 'node:readline';
import { asyncBufferFromFile, parquetMetadataAsync, parquetReadObjects } from 'hyparquet';

// The spans of a data set, one trace at a time (the spans of a trace are together).
async function* traces(profile) {
  const rl = readline.createInterface({ input: fs.createReadStream(`data/${profile}/spans.ndjson`), crlfDelay: Infinity });
  let t = [];
  for await (const line of rl) {
    const s = JSON.parse(line);
    if (t.length && s.traceId !== t[0].traceId) { yield t; t = []; }
    t.push(s);
  }
  if (t.length) yield t;
}
async function* sessions(files) {
  let s = [];
  for (const f of files) {
    const file = await asyncBufferFromFile(f);
    const metadata = await parquetMetadataAsync(file);
    let at = 0;
    for (const g of metadata.row_groups) {
      const n = Number(g.num_rows);
      for (const row of await parquetReadObjects({ file, metadata, rowStart: at, rowEnd: at + n })) {
        if (s.length && row.session_id !== s[0].session_id) { yield s; s = []; }
        s.push(row);
      }
      at += n;
    }
  }
  if (s.length) yield s;
}

// The text without the needles that the converter adds (the converter stops when the real text has one).
const bare = s => s.replace(/ (zqrareword|zqcommonword|zqalpha zqbeta zqgamma|zqgamma zqbeta zqalpha)(?=\n|$)/g, '');
const body = m => m.content + (m.tool_calls ?? []).map(c => `\n[tool_call ${c.function.name} ${c.id}] ${c.function.arguments}`).join('');
function render(input) {
  const names = {};
  return input.map(m => {
    for (const c of m.tool_calls ?? []) names[c.id] = c.function.name;
    return (m.role === 'tool' ? `tool ${names[m.tool_call_id] ?? ''} ${m.tool_call_id}: ` : `${m.role}: `) + body(m);
  }).join('\n');
}
const same = (a, b) => a.role === b.role && a.content === b.content && a.tool_call_id === b.tool_call_id && JSON.stringify(a.tool_calls ?? '') === JSON.stringify(b.tool_calls ?? '');
const extendsIt = (a, b) => b.length > a.length && a.every((m, i) => same(m, b[i])); // b = a + more messages

const n = { sessions: 0, calls: 0, toolSpans: 0, inputsEqualToTheRows: 0, outputsEqualToTheNextRow: 0, emptyOutputs: 0, outputsFromALaterRow: 0,
  wholeIsBeforePlusReplyPlusNew: 0, callsNotComparedWithTheCallBefore: 0, realGaps: 0, toolResultsInTheNextInput: 0 };
const bad = [];
const check = (ok, what) => { if (!ok && bad.push(what) > 20) throw new Error(bad.join('\n')); return ok; };

const whole = traces('real-lmcache'), fresh = traces('real-lmcache-new');
for await (const rows of sessions(process.argv.slice(2))) {
  const [w, f] = [(await whole.next()).value, (await fresh.next()).value];
  const id = rows[0].session_id;
  n.sessions++;
  if (!check(w && f && w.length === f.length, `${id}: no trace, or not the same spans in the two data sets`)) continue;
  // The two data sets differ only in the input of the model calls.
  w.forEach((s, i) => {
    const { input: a, ...x } = s, { input: b, ...y } = f[i];
    check(JSON.stringify(x) === JSON.stringify(y) && (s.spanType === 'model_generation' || a === b), `${id}: span ${i} differs between the two data sets`);
  });
  check(w[0].spanType === 'agent_run' && w.filter(s => s.spanType === 'agent_run').length === 1, `${id}: not one root span, first`);
  const at = w.flatMap((s, i) => (s.spanType === 'model_generation' ? [i] : []));
  if (!check(at.length === rows.length, `${id}: ${at.length} model spans for ${rows.length} rows`)) continue;
  rows.forEach((r, k) => {
    const s = w[at[k]], next = rows[k + 1], before = rows[k - 1];
    n.calls++;
    check(s.model === r.model && s.outputTokens === Number(r.output_length), `${id} call ${k}: model or output tokens`);
    if (check(bare(s.input) === render(r.input), `${id} call ${k}: the input is not the row's messages`)) n.inputsEqualToTheRows++;
    if (before && check(s.startedAt - w[at[k - 1]].endedAt === Math.round(r.pre_gap * 1000), `${id} call ${k}: the gap is not pre_gap`)) n.realGaps++;
    // The output: the assistant message that the next row has right after this row's messages.
    const reply = next && extendsIt(r.input, next.input) && next.input[r.input.length].role === 'assistant' ? next.input[r.input.length] : null;
    if (reply) { if (check(bare(s.output) === body(reply), `${id} call ${k}: the output is not the reply in the next row`)) n.outputsEqualToTheNextRow++; }
    else if (s.output === '') n.emptyOutputs++;
    else n.outputsFromALaterRow++; // the next row is another conversation; the converter looked further (WildClaw)
    // As recorded = the call before + its reply + the new messages (with the needles: the same text in every copy).
    if (before && extendsIt(before.input, r.input)) {
      const p = w[at[k - 1]], isReply = r.input[before.input.length].role === 'assistant';
      const parts = [p.input, ...(isReply ? [`assistant: ${p.output}`] : []), ...(f[at[k]].input ? [f[at[k]].input] : [])];
      if (check(s.input === parts.join('\n'), `${id} call ${k}: whole input != input before + reply + new messages`)) n.wholeIsBeforePlusReplyPlusNew++;
    } else if (before) n.callsNotComparedWithTheCallBefore++;
    else check(s.input === f[at[k]].input, `${id}: the first call must be the same in the two data sets`);
    // The tool spans of this call: they start when the call ends, and their result is in the input of the next call.
    for (let i = at[k] + 1; i < (at[k + 1] ?? w.length); i++) {
      n.toolSpans++;
      const t = w[i];
      check(t.spanType === 'tool_call' && t.startedAt === s.endedAt && t.endedAt >= t.startedAt && s.output.includes(t.input), `${id} call ${k}: a tool span is not a call of this reply`);
      if (w.slice(at[k] + 1).some(l => l.spanType === 'model_generation' && l.startedAt === t.endedAt && l.input.includes(t.output))) n.toolResultsInTheNextInput++;
      else check(false, `${id} call ${k}: the result of a tool span is not in the input of the call that starts at its end`);
    }
  });
}
check((await whole.next()).done && (await fresh.next()).done, 'more traces in the data sets than sessions in the rows');
console.log(JSON.stringify(n, null, 1));
if (bad.length) { console.error(bad.join('\n')); process.exit(1); }
