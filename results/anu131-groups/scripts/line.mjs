// One line of runs.jsonl for one load: node line.mjs <label> <binary> <set> <durability> <store> <output prefix> <rc> <settings>
import fs from 'node:fs';
const [label, bin, set, durability, store, out, rc, knobs] = process.argv.slice(2);
const read = (f) => { try { return JSON.parse(fs.readFileSync(f, 'utf8')); } catch { return null; } };
const i = read(`${store}.ingest.json`) ?? {}, t = fs.readFileSync(`${out}.time`, 'utf8');
const mem = fs.existsSync(`${out}.mem`) && fs.statSync(`${out}.mem`).size > 2 ? fs.readFileSync(`${out}.mem`, 'utf8').trim().split(' ').map(Number) : [];
const num = (re) => { const m = t.match(re); return m ? Number(m[1]) : null; };
const at = (xs, q) => { const s = [...xs].sort((a, b) => a - b); return s.length ? s[Math.min(s.length - 1, Math.ceil(q * s.length) - 1)] : null; };
// Disk and queries at one moment: right after the load, or after the merges that waited.
const moment = (name) => {
  const f = read(`${store}.ingest.${name}.json`), q = read(`${store}.q.${name}.json`);
  if (!f) return null;
  const bytes = (k) => f.snap?.[k]?.bytes ?? null;
  const queries = Object.entries(q?.queries ?? {}).filter(([k]) => /^Q[1-8]$/.test(k));
  const times = (p) => Object.fromEntries(queries.map(([k, v]) => [k, at(v.warm_ms ?? [], p)]));
  return { W: bytes('folder_file_bytes'), A: bytes('folder_allocated_bytes'), L: bytes('published_file_bytes'), q_ok: queries.filter(([, v]) => v.ok === true || v.status === 'ok').length, q_n: queries.length, p50_ms: times(0.5), p99_ms: times(0.99), best_ms: times(0.001) };
};
const merge = read(`${store}.merge.json`), merged = moment('merged');
if (merged) merged.L = merge?.published_file_bytes ?? null; // the files that the store names after the merges
console.log(JSON.stringify({
  label, bin, set, durability, knobs, rc: Number(rc), seconds: i.ingest_seconds ?? null, spans: i.spans ?? null, commits: i.commits ?? null, segments: i.segments ?? null,
  groups: i.bulk_load ?? null, texts_from_earlier: i.texts_from_earlier, peak_anon_bytes: mem[0] ?? null, peak_file_bytes: mem[1] ?? null, peak_rss_bytes: i.peak_rss_bytes ?? null,
  user_s: num(/User time \(seconds\): ([\d.]+)/), sys_s: num(/System time \(seconds\): ([\d.]+)/), written_bytes: (num(/File system outputs: (\d+)/) ?? 0) * 512,
  load: moment('load'), merge, merged, ended: new Date().toISOString(),
}));
