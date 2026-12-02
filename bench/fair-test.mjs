// Self-test of bench/fair.mjs: the rules every rival harness uses (ANU-70). No engine, no data set: synthetic spans in
// a temp dir. usage: node bench/fair-test.mjs   (exit 1 when a rule is broken)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import * as fair from './fair.mjs';

let failed = 0;
const expect = (cond, what) => {
  console.log(cond ? 'pass' : 'FAIL', what);
  if (!cond) failed++;
};

// A data dir with one Q4 trace of one span.
const span = {
  traceId: 't1', userId: 'u1', spanId: 's1', parentSpanId: null, name: 'agent run', spanType: 'agent_run', model: null,
  startedAt: 1700000000000, endedAt: 1700000000123, inputTokens: 1, outputTokens: 0, error: null, input: 'hello world', output: '',
};
const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'fair-test-'));
const line = JSON.stringify(span);
const t = { traceId: 't1', spans: 1, bytes: Buffer.byteLength(line) + 1 };
fs.writeFileSync(path.join(dir, 'truth.json'), JSON.stringify({ q4_traces: [t] }));
fs.writeFileSync(path.join(dir, 'q4-ref.ndjson'), line + '\n');
fair.useQ4Ref(dir);
const q4 = patch => fair.checkQ4Trace([{ ...span, ...patch }], t)[0];

// Numbers: exact integers, as the Rust checkers (serde_json Value equality).
expect(q4({}) === true, 'Q4: the same span passes');
expect(q4({ inputTokens: '1', startedAt: '1700000000000' }) === true, 'Q4: a driver string of digits is an integer on purpose');
expect(q4({ startedAt: 1700000000000n }) === true, 'Q4: a BigInt of the right value passes');
expect(q4({ inputTokens: true }) === false, 'Q4: boolean true is not the integer 1');
expect(q4({ outputTokens: '' }) === false, 'Q4: an empty string is not the integer 0');
expect(q4({ outputTokens: false }) === false, 'Q4: boolean false is not the integer 0');
expect(q4({ inputTokens: 1.9 }) === false, 'Q4: 1.9 is not 1');
expect(q4({ inputTokens: '1.0' }) === false, 'Q4: the string 1.0 is not an integer string');
expect(q4({ inputTokens: ' 1' }) === false, 'Q4: a string with a space is not an integer string');
expect(q4({ inputTokens: NaN }) === false, 'Q4: NaN is not a number of the data');
expect(q4({ endedAt: Infinity }) === false, 'Q4: Infinity is not a number of the data');
expect(q4({ inputTokens: [1] }) === false, 'Q4: an array is not an integer');
expect(q4({ input: 'hello wored' }) === false, 'Q4: a changed letter of the same length fails');
expect(q4({ model: '' }) === false, 'Q4: an empty string is not null');

fs.rmSync(dir, { recursive: true, force: true });
console.log(failed ? `${failed} FAILED` : 'all passed');
process.exitCode = failed ? 1 : 0;
