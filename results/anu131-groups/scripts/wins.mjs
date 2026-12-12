// The list of our places in the race of F105 (the hard gate of the groups, ANU-131): every data set and column where Magpie
// is first or second, with the value that would take the place away. Read from the result files, full precision.
// A rival counts as in bench/fair-summary.mjs: its fair default variant, its step passed every check, a right answer;
// for L an exact size only.
// usage: node results/anu131-groups/scripts/wins.mjs [--json]      (from the root of the repo)
import fs from 'node:fs';
import path from 'node:path';
import { median, p99 } from '../../../bench/fair-summary.mjs';
const M = 'm7gd.4xlarge-2026-12-05';
const DEF = { magpie: 'zstd9-b1048576', sqlite: 'fts5-disk', duckdb: 'fts-art-full', tantivy: 'fair-lz4', lancedb: 'default', chdb: 'textindex-fsync',
  clickhouse: 'textindex-pos', quickwit: 'default', greptimedb: 'fulltext-sync', postgres: 'gin', paradedb: 'bm25', elasticsearch: 'default', doris: 'inverted', openobserve: 'fts' };
const dirs = [['', `results/fair/${M}`], ['latest ', `results/fair-latest/${M}`], ['', `results/fair-doris/${M}`]];
const manifests = dirs.flatMap(([, d]) => fs.readdirSync(d).filter(f => f.startsWith('manifest-')).map(f => JSON.parse(fs.readFileSync(path.join(d, f), 'utf8'))));
const passed = (profile, step, lane) => { const m = manifests.find(x => x.profile === profile && (x.lane ?? 'pinned') === lane && x.planned.includes(step)); const s = m?.steps?.find(x => x.step === step); return !!s && s.codes.length === 0; };
const Q = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
export const places = () => {
  const out = [];
  for (const profile of ['dev', 'small', 'real-wildchat', 'heavy']) {
    const rows = [];
    for (const [label, d] of dirs) for (const [eng, v] of Object.entries(DEF)) {
      const f = path.join(d, `${eng}-${v}-${profile}.json`);
      if (!fs.existsSync(f) || !passed(profile, `${eng}:${v}`, label ? 'latest' : 'pinned')) continue;
      const r = JSON.parse(fs.readFileSync(f, 'utf8')); const h = r.disk_inventory?.snapshots?.[0];
      const c = { 'load s': r.ingest_seconds, 'disk W MB': h?.folder_file_bytes?.bytes / 1e6, 'disk A MB': h?.folder_allocated_bytes?.bytes / 1e6,
        'disk L MB': h?.published_file_bytes?.exact ? h.published_file_bytes.bytes / 1e6 : undefined };
      for (const q of Q) { const x = r.queries?.[q]; if (x?.status === 'ok' && x.ok === true) { c[`${q} p50 ms`] = median(x.warm_ms); c[`${q} p99 ms`] = p99(x.warm_ms); } }
      rows.push({ name: `${label}${eng}`, c });
    }
    for (const col of Object.keys(rows[0].c)) {
      const s = rows.filter(r => Number.isFinite(r.c[col])).sort((a, b) => a.c[col] - b.c[col]);
      const i = s.findIndex(r => r.name === 'magpie');
      if (i < 0) continue;
      out.push({ set: profile, col, place: i + 1, of: s.length, magpie: s[i].c[col], before: s[i - 1] && [s[i - 1].name, s[i - 1].c[col]], next: s[i + 1] && [s[i + 1].name, s[i + 1].c[col]] });
    }
  }
  return out;
};
const f = x => x >= 100 ? x.toFixed(1) : x >= 1 ? x.toFixed(2) : x.toFixed(5);
if (import.meta.url === `file://${fs.realpathSync(process.argv[1])}`) {
  const all = places();
  if (process.argv[2] === '--json') console.log(JSON.stringify(all, null, 1));
  else {
    for (const set of ['small', 'real-wildchat', 'heavy', 'dev']) {
      const mine = all.filter(p => p.set === set);
      console.log(`\n### ${set}: ${mine.filter(p => p.place === 1).length} first places, ${mine.filter(p => p.place === 2).length} second places, of ${mine.length} columns\n`);
      console.log('| column | place | Magpie | the next engine (the place is lost at this value) | room |\n|---|---|---:|---|---:|');
      for (const p of mine.filter(p => p.place <= 2)) console.log(`| ${p.col} | ${p.place} of ${p.of} | ${f(p.magpie)} | ${p.next[0]} ${f(p.next[1])} | +${((p.next[1] / p.magpie - 1) * 100).toFixed(1)}% |`);
      console.log(`\nNot first and not second: ${mine.filter(p => p.place > 2).map(p => `${p.col} (${p.place} of ${p.of})`).join(', ') || 'none'}.`);
    }
  }
}
