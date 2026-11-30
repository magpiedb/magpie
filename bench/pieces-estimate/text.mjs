// All text (input, output) of a spans.ndjson to stdout, in file order. For `zstd` on a pipe: bytes only.
import fs from 'node:fs';
const fd = fs.openSync(process.argv[2], 'r');
const chunk = Buffer.allocUnsafe(64 << 20);
let rest = null;
const out = [];
const flush = () => { if (out.length) { fs.writeSync(1, Buffer.concat(out)); out.length = 0; } };
for (;;) {
  const n = fs.readSync(fd, chunk, 0, chunk.length, null);
  if (n === 0) break;
  const buf = rest ? Buffer.concat([rest, chunk.subarray(0, n)]) : chunk.subarray(0, n);
  let from = 0;
  for (;;) {
    const nl = buf.indexOf(10, from);
    if (nl < 0) break;
    const v = JSON.parse(buf.toString('utf8', from, nl));
    if (v.input) out.push(Buffer.from(v.input));
    if (v.output) out.push(Buffer.from(v.output));
    if (out.length > 4096) flush();
    from = nl + 1;
  }
  rest = from < buf.length ? Buffer.from(buf.subarray(from)) : null;
}
flush();
