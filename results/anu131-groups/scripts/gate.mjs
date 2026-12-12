// The hard gate of the groups (ANU-131): the timed rounds next to the list of our places (WINS.md). For each data set and
// column: today's way, the new way right after the load, and the new way after the merges that run in the background.
// Each number is the median of the runs (rounds x write log off and on). Today's way: the two builds of main, before and
// after D531 to D550 (`main`: dbb91eb9, `main2`: f86b899b); the gate is against main2. Markdown; exit 1 when it fails.
// usage: node results/anu131-groups/scripts/gate.mjs <runs.jsonl> [<folder of today's fair results of the others>]
import fs from 'node:fs';
import path from 'node:path';
import { median, p99 } from '../../../bench/fair-summary.mjs';
import { places } from './wins.mjs';
const [file, fair] = process.argv.slice(2);
const runs = fs.readFileSync(file, 'utf8').trim().split('\n').map(l => JSON.parse(l)).filter(r => r.load);
const f = x => x == null ? '-' : x >= 100 ? x.toFixed(1) : x >= 1 ? x.toFixed(2) : x.toFixed(4);
const pct = (a, b) => `${a >= b ? '+' : ''}${((a / b - 1) * 100).toFixed(1)}%`;
const value = (m, col) => {
  const [a, b] = col.split(' ');
  return a === 'disk' ? m[b] / 1e6 : m[b === 'p50' ? 'p50_ms' : 'p99_ms'][a];
};
const med = (rs, at, col) => { const xs = rs.map(r => r[at] && value(r[at], col)).filter(Number.isFinite); return xs.length ? median(xs) : null; };
// The others, measured today on the same machine (their fair result files).
const today = {};
if (fair) for (const n of fs.readdirSync(fair)) {
  const r = n.match(/^([a-z]+)-.*-(small|real-wildchat|real-swe-smith|heavy)\.json$/);
  if (!r || n.startsWith('manifest') || r[1] === 'magpie') continue;
  const j = JSON.parse(fs.readFileSync(path.join(fair, n), 'utf8')), h = j.disk_inventory?.snapshots?.[0], c = { load: j.ingest_seconds };
  for (const [k, v] of [['W', 'folder_file_bytes'], ['A', 'folder_allocated_bytes'], ['L', 'published_file_bytes']]) c[`disk ${k} MB`] = h?.[v]?.bytes / 1e6;
  for (const [q, x] of Object.entries(j.queries ?? {})) if (x.ok === true) { c[`${q} p50 ms`] = median(x.warm_ms); c[`${q} p99 ms`] = p99(x.warm_ms); }
  (today[r[2]] ??= {})[r[1]] = c;
}
const wins = places(), bad = [], soon = [];
for (const set of [...new Set(runs.map(r => r.set))]) {
  const of = bin => runs.filter(r => r.set === set && r.bin === bin);
  const [old, main, now] = [of('main'), of('main2'), of('groups')];
  if (!main.length || !now.length) continue;
  console.log(`\n### ${set}: ${old.length} and ${main.length} runs of today's way, ${now.length} of the new way\n`);
  const wrong = [...old, ...main, ...now].filter(r => r.rc !== 0 || [r.load, r.merged].some(m => m && m.q_ok !== m.q_n));
  console.log(`Answers: ${wrong.length ? `WRONG in ${wrong.map(r => r.label).join(', ')}` : 'every checked answer right, right after the load and after the merges'}.\n`);
  if (wrong.length) bad.push(`${set}: wrong answers`);
  console.log(`| column | place in F105 | lost at | main before D531 | today's way (main) | new, right after the load | new, after the merges | against today's way |${fair ? ' the others today |' : ''}\n|---|---|---:|---:|---:|---:|---:|---:|${fair ? '---|' : ''}`);
  const cols = ['disk W MB', 'disk A MB', 'disk L MB', ...['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'].flatMap(q => [`${q} p50 ms`, `${q} p99 ms`])];
  for (const col of cols) {
    const w = wins.find(p => p.set === set && p.col === col), mine = w && w.place <= 2;
    const [a, b, c] = [med(main, 'load', col), med(now, 'load', col), med(now, 'merged', col)];
    const lost = x => mine && x >= w.next[1];
    const mark = x => `${f(x)}${lost(x) ? ' **lost**' : ''}`;
    if (lost(b)) soon.push(`${set} ${col}: ${f(b)}, lost at ${f(w.next[1])} (${w.next[0]}); today's way ${f(a)}`);
    if (lost(c)) bad.push(`${set} ${col}: the place is lost: ${f(c)}, ${w.next[0]} has ${f(w.next[1])}; today's way ${f(a)}`);
    if (col.startsWith('disk') && c > a * 1.01) bad.push(`${set} ${col}: ${pct(c, a)}`);
    if (col.endsWith('p50 ms') && c > a * 1.1) bad.push(`${set} ${col}: ${pct(c, a)} (${f(a)} to ${f(c)})`);
    const others = Object.entries(today[set] ?? {}).filter(([, v]) => Number.isFinite(v[col])).sort((x, y) => x[1][col] - y[1][col]).slice(0, 2).map(([n, v]) => `${n} ${f(v[col])}`).join(', ');
    console.log(`| ${col} | ${w ? `${w.place} of ${w.of}` : '-'} | ${mine ? `${f(w.next[1])} (${w.next[0]})` : '-'} | ${mark(med(old, 'load', col))} | ${mark(a)} | ${mark(b)} | ${mark(c)} | ${pct(c, a)} |${fair ? ` ${others || '-'} |` : ''}`);
  }
}
console.log(`\nRight after the load, before the merges, these places are lost: ${soon.length ? `\n\n- ${soon.join('\n- ')}` : 'none'}.`);
console.log(`\nAfter the merges the gate ${bad.length ? `FAILS:\n\n- ${bad.join('\n- ')}` : 'holds: no place lost, no query more than 10% slower, the disk within +1%, every answer right.'}`);
process.exit(bad.length ? 1 : 0);
