// Test of bench/real/truth-from-spans.mjs on a small hand-made file with known answers (no data/ needed).
// usage: node bench/real/truth-from-spans-test.mjs   (exit 1 on a wrong answer)
// The real proof of its rules is the byte-for-byte rebuild of the four truth.json files of bench/real (README.md
// "Truth from the spans"); this test pins the word rules and the refusals.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const SCRIPT = path.join(import.meta.dirname, 'truth-from-spans.mjs');
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'truth-from-spans-'));
const DAY = 86_400_000, END = Date.UTC(2026, 10, 1);
const base = {
  profile: 'real-base', source: { dataset: 'test' }, needles: { RARE: 'zqrareword', COMMON: 'zqcommonword', PHRASE: 'zqalpha zqbeta zqgamma', DECOY: 'zqgamma zqbeta zqalpha' },
  params: { END }, convert: { n: 1 },
};
fs.writeFileSync(path.join(dir, 'base.json'), JSON.stringify(base));

let n = 0;
const span = (traceId, userId, spanType, extra) => ({
  traceId, userId, spanId: `s${String(n++).padStart(3, '0')}`, parentSpanId: spanType === 'agent_run' ? null : 'r', name: spanType,
  spanType, model: spanType === 'model_generation' ? (extra.model ?? 'm1') : null, startedAt: extra.t, endedAt: extra.t + 10,
  inputTokens: extra.it ?? 0, outputTokens: extra.ot ?? 0, error: extra.error ?? null, input: extra.input ?? '', output: extra.output ?? '',
});
const late = END - DAY, early = END - 10 * DAY;
const A = [
  span('tA', 'user_7', 'agent_run', { t: late, input: 'user: hi' }),
  span('tA', 'user_7', 'model_generation', { t: late + 1, it: 5, ot: 3, input: 'x', output: 'reply ZQCommonWord' }), // case: counts
  span('tA', 'user_7', 'tool_call', { t: late + 2, input: 'ls', output: 'out zqcommonword', error: 'Invalid `x`' }), // Q8
  span('tA', 'user_7', 'model_generation', { t: late + 3, it: 7, ot: 1, input: 'a zqalpha\nzqbeta, zqgamma b', output: 'zqrareword_x' }), // phrase over a line end; '_' is no word letter
];
const B = [
  span('tB', 'user_1', 'agent_run', { t: early }),
  span('tB', 'user_1', 'model_generation', { t: early + 1, model: 'm2', it: 100, ot: 1, input: 'zqgamma zqbeta zqalpha', output: 'xzqcommonword zqrarewordy' }), // decoy; glued: no
  span('tB', 'user_1', 'tool_call', { t: early + 2, output: 'zqcommonword' }), // tool, but before AGG_FROM: not Q8
  span('tB', 'user_1', 'model_generation', { t: early + 3, model: 'm2', input: `zqalpha ${'q'.repeat(300)} zqbeta zqgamma`, output: '中zqrareword' }), // long word between: no phrase; CJK next to it: yes
];
const lines = [...A, ...B].map(s => JSON.stringify(s)).join('\n') + '\n';
const spans = path.join(dir, 'spans.ndjson');
fs.writeFileSync(spans, lines);
const run = (file, profile) => execFileSync(process.execPath, [SCRIPT, file, path.join(dir, 'base.json'), path.join(dir, 'out.json'), ...(profile ? [profile] : [])], { stdio: ['ignore', 'pipe', 'pipe'] });

run(spans, 'real-derived');
const t = JSON.parse(fs.readFileSync(path.join(dir, 'out.json'), 'utf8'));
assert.equal(t.profile, 'real-derived');
assert.equal(t.spans, 8);
assert.equal(t.traces, 2);
assert.equal(t.bytes, Buffer.byteLength(lines));
assert.equal(t.q1_rare_spans, 2, 'zqrareword_x and 中zqrareword');
assert.equal(t.q2_common_spans, 3);
assert.deepEqual(t.q2_newest50, [A[2].spanId, A[1].spanId, B[2].spanId]);
assert.equal(t.q3_phrase_spans, 1, 'the phrase over a line end; not the decoy, not with a long word between');
assert.deepEqual(t.params, { AGG_FROM: END - 7 * DAY, END, Q5_USER: 'user_7', Q7_MODEL: 'm1' });
assert.deepEqual(t.q5_newest50, ['tA']);
assert.deepEqual(t.q6_tokens_by_model, { m1: 16 });
assert.equal(t.q7_traces, 1);
assert.deepEqual(t.q7_newest50, ['tA']);
assert.equal(t.q8_spans, 1);
assert.deepEqual(t.q4_traces.map(x => [x.traceId, x.spans]), [['tA', 4], ['tB', 4]]);
assert.equal(t.q4_traces[0].bytes, A.reduce((s, x) => s + Buffer.byteLength(JSON.stringify(x)) + 1, 0));
assert.deepEqual(t.models, { m1: { traces: 1, tool_error_traces: 1 }, m2: { traces: 1, tool_error_traces: 0 } });
assert.deepEqual(t.convert, base.convert);
assert.equal(t.derived.from, 'real-base');
assert.match(t.derived.spans_sha256, /^[0-9a-f]{64}$/);
run(spans);
assert.equal(JSON.parse(fs.readFileSync(path.join(dir, 'out.json'), 'utf8')).derived, undefined, 'no derived key for the base profile');

// Refusals: a trace that is not together, a root that is not first, no line end at the end.
const refuse = (name, text, want) => {
  const f = path.join(dir, name);
  fs.writeFileSync(f, text);
  assert.throws(() => run(f), e => e.stderr.toString().includes(want), name);
};
refuse('split.ndjson', [A[0], A[1], B[0], B[1], { ...A[0], spanId: 'r2' }].map(s => JSON.stringify(s)).join('\n') + '\n', 'not together');
refuse('root.ndjson', [A[1], A[0]].map(s => JSON.stringify(s)).join('\n') + '\n', 'not the root');
refuse('end.ndjson', lines.slice(0, -1), 'line end');
fs.rmSync(dir, { recursive: true });
console.log('truth-from-spans-test: ok');
