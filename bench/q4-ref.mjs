// The reference of the strong Q4 check: the lines of data/<profile>/spans.ndjson of the traces in truth.q4_traces,
// written to data/<profile>/q4-ref.ndjson (made from the data, like extra.ndjson; truth.json does not change).
// Each harness compares every span it reads back for Q4, all 14 fields, value by value, with these lines.
// The file is checked against the truth before it is written: per trace, its span count and the sum of its line bytes
// (UTF-8, with '\n') must be truth.q4_traces[i].spans and .bytes, so the reference is the data the truth was made from.
// usage: node bench/q4-ref.mjs <profile>   (exit 1 when the data does not fit the truth)
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const profile = process.argv[2];
if (!profile) { console.error('usage: node bench/q4-ref.mjs <profile>'); process.exit(2); }
const dir = path.resolve(import.meta.dirname, '../data', profile);
const truth = JSON.parse(fs.readFileSync(path.join(dir, 'truth.json'), 'utf8'));
if (!truth.q4_traces?.length) { console.error('truth.q4_traces is empty: Q4 cannot be checked'); process.exit(1); }
const want = new Map(truth.q4_traces.map(t => [t.traceId, { t, lines: [], bytes: 0 }]));
// Split on '\n' only: real text has U+2028/U+2029 (written as escapes, but do not depend on it).
const rl = readline.createInterface({ input: fs.createReadStream(path.join(dir, 'spans.ndjson')), crlfDelay: Infinity });
for await (const line of rl) {
  if (!line) continue;
  const id = line.slice(12, line.indexOf('"', 12)); // every line starts with {"traceId":"
  const w = want.get(id);
  if (!w) continue;
  if (JSON.parse(line).traceId !== id) throw new Error(`line does not start with its traceId: ${id}`);
  w.lines.push(line);
  w.bytes += Buffer.byteLength(line) + 1;
}
const bad = [...want.values()].filter(w => w.lines.length !== w.t.spans || w.bytes !== w.t.bytes);
if (bad.length) {
  for (const w of bad) console.error(`trace ${w.t.traceId}: ${w.lines.length} spans / ${w.bytes} bytes in the data, truth ${w.t.spans} / ${w.t.bytes}`);
  process.exit(1);
}
const out = path.join(dir, 'q4-ref.ndjson');
fs.writeFileSync(`${out}.tmp`, [...want.values()].flatMap(w => w.lines).join('\n') + '\n');
fs.renameSync(`${out}.tmp`, out);
console.log(`q4-ref: ${want.size} traces, ${bad.length} wrong -> ${out}`);
