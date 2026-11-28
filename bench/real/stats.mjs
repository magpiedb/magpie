// Text stats of a produced data set, measured on its spans.ndjson.
// usage: node bench/real/stats.mjs data/real-<name>
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const dir = process.argv[2];
// "JSON": an object key like {"name": ...  "Code": a ``` fence, or 3+ lines that look like code.
const JSON_RE = /\{\s*"[^"\\\n]{1,80}"\s*:/;
const CODE_LINE = /^\s*(def |class |import |from \S+ import |return\b|function\b|const |let |var |#include|public |private |(if|for|while) .*[:{]\s*$|.*;\s*$|\}\s*$)/gm;
const isCode = s => s.includes('```') || (s.match(CODE_LINE)?.length ?? 0) >= 3;
// Script check: a span is "other-script" when more than 30% of its letters are not a-z/A-Z (CJK, Cyrillic,
// Arabic, ...). Latin-script languages (Spanish, French, ...) count as latin-script, so this is a lower bound
// for "not English". A stop-word check was tried and dropped: it marks file lists and logs as not English.
function script(s) {
  const letters = s.match(/\p{L}/gu)?.length ?? 0;
  if (!letters) return 'no-letters';
  const ascii = s.match(/[A-Za-z]/g)?.length ?? 0;
  return (letters - ascii) / letters > 0.3 ? 'other-script' : 'latin-script';
}

const st = { spans: 0, bytes: 0, byType: {}, json: 0, code: 0, jsonOrCode: 0, lang: {}, withError: 0 };
const traces = new Set(), sizes = [], sys = new Map();
const rl = readline.createInterface({ input: fs.createReadStream(path.join(dir, 'spans.ndjson')), crlfDelay: Infinity });
for await (const line of rl) {
  const s = JSON.parse(line);
  const b = Buffer.byteLength(line) + 1;
  st.spans++; st.bytes += b; sizes.push(b);
  traces.add(s.traceId);
  st.byType[s.spanType] = (st.byType[s.spanType] ?? 0) + 1;
  if (s.error != null) st.withError++;
  const t = `${s.input}\n${s.output}`;
  const j = JSON_RE.test(t), c = isCode(t);
  st.json += j; st.code += c; st.jsonOrCode += j || c;
  const l = script(t);
  st.lang[l] = (st.lang[l] ?? 0) + 1;
  // the system prompt is the first message of the first LLM input of a trace
  if (s.spanType === 'model_generation' && s.input.startsWith('system: ')) {
    const end = s.input.indexOf('\nuser: ');
    const p = s.input.slice(8, end < 0 ? undefined : end);
    sys.set(p, (sys.get(p) ?? 0) + 1);
  }
}
const sorted = Float64Array.from(sizes).sort();
const pct = p => sorted[Math.floor(sorted.length * p)];
const share = n => +(n / st.spans).toFixed(4);
const prompts = [...sys.values()].sort((a, b) => b - a);
const withSys = prompts.reduce((a, b) => a + b, 0);
console.log(JSON.stringify({
  dir, spans: st.spans, traces: traces.size, bytes: st.bytes, byType: st.byType, spansWithError: st.withError,
  spanBytes: { avg: Math.round(st.bytes / st.spans), p50: pct(0.5), p90: pct(0.9), p99: pct(0.99), max: sorted.at(-1) },
  share: { json: share(st.json), code: share(st.code), jsonOrCode: share(st.jsonOrCode) },
  script: Object.fromEntries(Object.entries(st.lang).map(([k, v]) => [k, share(v)])),
  systemPrompt: { tracesWithOne: withSys, distinct: prompts.length, top3: prompts.slice(0, 3),
    topShareOfTraces: withSys ? +(prompts[0] / traces.size).toFixed(4) : 0 },
}, null, 1));
