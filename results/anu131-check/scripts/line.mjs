// One line of runs.jsonl for one load: node line.mjs <label> <binary> <set> <durability> <store> <time file> <rc> <knobs>
import fs from 'node:fs';
const [label, bin, set, durability, store, timeFile, rc, knobs] = process.argv.slice(2);
const read = (f) => { try { return JSON.parse(fs.readFileSync(f, 'utf8')); } catch { return null; } };
const i = read(`${store}.ingest.json`) ?? {}, q = read(`${store}.q.json`);
const t = fs.readFileSync(timeFile, 'utf8');
const memFile = timeFile.replace(/\.time$/, '.mem');
const mem = fs.existsSync(memFile) && fs.statSync(memFile).size > 2 ? fs.readFileSync(memFile, 'utf8').trim().split(' ').map(Number) : null;
const num = (re) => { const m = t.match(re); return m ? Number(m[1]) : null; };
const bytes = (k) => i.snap?.[k]?.bytes ?? null;
const median = (xs) => { const s = [...xs].sort((a, b) => a - b); return s.length ? s[s.length >> 1] : null; };
const queries = Object.entries(q?.queries ?? {}).filter(([k]) => /^Q[1-8]$/.test(k));
console.log(JSON.stringify({
  label, bin, set, durability, knobs, rc: Number(rc), seconds: i.ingest_seconds ?? null, spans: i.spans ?? null, commits: i.commits ?? null,
  segments: i.segments ?? null, W: bytes('folder_file_bytes'), A: bytes('folder_allocated_bytes'), L: bytes('published_file_bytes'),
  ...(mem ? { peak_anon_bytes: mem[0], peak_file_bytes: mem[1] } : {}),
  peak_rss_bytes: i.peak_rss_bytes ?? null, user_s: num(/User time \(seconds\): ([\d.]+)/), sys_s: num(/System time \(seconds\): ([\d.]+)/),
  q_ok: queries.filter(([, v]) => v.ok === true || v.status === 'ok').length, q_n: queries.length,
  ...(process.env.QUERY_RUNS ? { q_p50_ms: Object.fromEntries(queries.map(([k, v]) => [k, median(v.warm_ms ?? [])])) } : {}),
  ended: new Date().toISOString(),
}));
