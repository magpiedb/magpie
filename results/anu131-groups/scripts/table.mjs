// The table of the loads (F-G-1) from runs.jsonl: medians per data set, write log off and on, and per build.
// usage: node results/anu131-groups/scripts/table.mjs <runs.jsonl> [cpus]
import fs from 'node:fs';
const runs = fs.readFileSync(process.argv[2], 'utf8').trim().split('\n').map(l => JSON.parse(l)).filter(r => r.load);
const median = xs => { const s = xs.filter(Number.isFinite).sort((a, b) => a - b), n = s.length; return n ? (s[(n - 1) >> 1] + s[n >> 1]) / 2 : NaN; };
const cpus = process.argv[3] === 'cpus';
const key = r => cpus ? `${r.set}, ${r.label.match(/^cpu(\d+)/)[1]} CPUs` : `${r.set}, log ${r.durability === 'none' ? 'off' : 'on'}`;
const names = { main: 'main before D531', main2: 'main', groups: 'new' };
console.log(`| load | build | runs | seconds, median (all) | against main | CPU s | own memory, MiB | written, GB | segments, after the merges | disk, MB, after the merges | merges after it, s |\n|---|---|---:|---|---:|---:|---:|---:|---|---|---:|`);
for (const k of [...new Set(runs.map(key))]) {
  const of = b => runs.filter(r => key(r) === k && r.bin === b);
  const base = median(of('main2').map(r => r.seconds)), disk = median(of('main2').map(r => r.load.W));
  for (const b of ['main', 'main2', 'groups']) {
    const rs = of(b); if (!rs.length) continue;
    const m = f => median(rs.map(f)), s = m(r => r.seconds), merged = m(r => r.merged?.W ?? NaN);
    console.log(`| ${k} | ${names[b]} | ${rs.length} | **${s.toFixed(1)}** (${rs.map(r => r.seconds.toFixed(1)).join(', ')}) | ${b === 'groups' ? `**${(base / s).toFixed(2)}x**` : b === 'main' ? `${(base / s).toFixed(2)}x` : '-'} | ${m(r => r.user_s + r.sys_s).toFixed(0)} | ${(m(r => r.peak_anon_bytes) / 2 ** 20).toFixed(0)} | ${(m(r => r.written_bytes) / 1e9).toFixed(1)} | ${m(r => r.segments)}${Number.isFinite(merged) ? `, ${m(r => r.merge.segments_after)}` : ''} | ${(m(r => r.load.W) / 1e6).toFixed(1)}${Number.isFinite(merged) ? `, ${(merged / 1e6).toFixed(1)} (${merged >= disk ? '+' : ''}${((merged / disk - 1) * 100).toFixed(2)}%)` : ''} | ${Number.isFinite(merged) ? m(r => r.merge.merge_seconds).toFixed(1) : '-'} |`);
  }
}
