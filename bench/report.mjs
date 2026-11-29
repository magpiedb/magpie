// Print one markdown table per profile from results/*.json. usage: node bench/report.mjs [profile]
import fs from 'node:fs';
import path from 'node:path';

const dir = path.resolve(import.meta.dirname, '../results');
const only = process.argv[2];
const all = fs.readdirSync(dir).filter(f => f.endsWith('.json') && !f.startsWith('deep-') && !f.startsWith('stress-') && !f.startsWith('scale-')).map(f => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8'))).filter(r => r.engine && r.profile); // engine runs only (not s3-*, ...)
const med = a => [...a].sort((x, y) => x - y)[a.length >> 1];
const fmt = n => (n >= 100 ? Math.round(n).toLocaleString('en-US') : n >= 10 ? n.toFixed(1) : n.toFixed(2));
const QS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];

for (const profile of [...new Set(all.map(r => r.profile))].sort()) {
  if (only && profile !== only) continue;
  const rs = all.filter(r => r.profile === profile).sort((a, b) => `${a.engine}${a.variant}`.localeCompare(`${b.engine}${b.variant}`));
  console.log(`\n### ${profile} (warm median ms; FAIL = wrong answer; n/a = cannot answer)\n`);
  console.log(`| engine | ingest s | spans/s | disk / raw | ${QS.join(' | ')} |`);
  console.log(`|---|---|---|---|${QS.map(() => '---').join('|')}|`);
  for (const r of rs) {
    const cells = QS.map(q => {
      const x = r.queries?.[q];
      if (!x) return 'n/a';
      if (!x.ok) return /not supported/i.test(x.note ?? '') ? 'n/a' : 'FAIL';
      return fmt(med(x.warm_ms));
    });
    console.log(`| ${r.engine}/${r.variant} | ${fmt(r.ingest_seconds)} | ${Math.round(r.ingest_spans_per_sec).toLocaleString('en-US')} | ${(r.disk_bytes / r.raw_bytes).toFixed(2)} | ${cells.join(' | ')} |`);
  }
}
