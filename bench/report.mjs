// Print one markdown table per profile from results/*.json. usage: node bench/report.mjs [profile]
import fs from 'node:fs';
import path from 'node:path';

const dir = process.env.RESULTS ?? path.resolve(import.meta.dirname, '../results'); // RESULTS: another folder, for checks
const only = process.argv[2];
const all = fs.readdirSync(dir).filter(f => f.endsWith('.json') && !f.startsWith('deep-') && !f.startsWith('stress-') && !f.startsWith('scale-')).map(f => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8'))).filter(r => r.engine && r.profile); // engine runs only (not s3-*, ...)
const med = a => [...a].sort((x, y) => x - y)[a.length >> 1];
const fmt = n => (n >= 100 ? Math.round(n).toLocaleString('en-US') : n >= 10 ? n.toFixed(1) : n.toFixed(2));
const QS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
const QX = ['Q12', 'Q13', 'Q14', 'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23']; // after the extra load (SPEC)
// n/a only for a query its harness declared unsupported: `status: 'unsupported'` (bench/fair.mjs runQueries). Result
// files written before the status field have the declared cells in this list (from those harnesses' code), never from
// the text of a note: an error message can say "not supported" too.
const LEGACY_UNSUPPORTED = { 'magpie/zstd': ['Q12', 'Q16b'], 'mastra-duckdb/api': ['Q1', 'Q2', 'Q3', 'Q8'] };
const hasStatus = r => Object.values(r.queries ?? {}).some(x => x.status);
const cell = (r, q, missing) => {
  const x = r.queries?.[q];
  if (!x) return hasStatus(r) && QS.includes(q) ? 'FAIL' : missing; // a new result file must have every Q1..Q8
  const unsupported = x.status ? x.status === 'unsupported' : (LEGACY_UNSUPPORTED[`${r.engine}/${r.variant}`] ?? []).includes(q);
  if (unsupported) return 'n/a';
  if (x.ok !== true || (x.status && x.status !== 'ok')) return 'FAIL';
  return fmt(med(x.warm_ms)) + (x.client_side ? '*' : '');
};

for (const profile of [...new Set(all.map(r => r.profile))].sort()) {
  if (only && profile !== only) continue;
  const rs = all.filter(r => r.profile === profile).sort((a, b) => `${a.engine}${a.variant}`.localeCompare(`${b.engine}${b.variant}`));
  console.log(`\n### ${profile} (warm median ms; FAIL = wrong answer; n/a = cannot answer)\n`);
  // disk / raw: the old single number. live and store / raw: the two numbers of the fair re-run (bench/fair.mjs), '-' if the file has none.
  const ratio = (n, r) => (n == null ? '-' : (n / r.raw_bytes).toFixed(2));
  console.log(`| engine | ingest s | spans/s | disk / raw | live / raw | store / raw | ack | ${QS.join(' | ')} |`);
  console.log(`|---|---|---|---|---|---|---|${QS.map(() => '---').join('|')}|`);
  for (const r of rs) {
    const cells = QS.map(q => cell(r, q, 'n/a'));
    console.log(`| ${r.engine}/${r.variant} | ${fmt(r.ingest_seconds)} | ${Math.round(r.ingest_spans_per_sec).toLocaleString('en-US')} | ${(r.disk_bytes / r.raw_bytes).toFixed(2)} | ${ratio(r.disk_live_bytes, r)} | ${ratio(r.disk_store_bytes, r)} | ${r.durability ?? '-'} | ${cells.join(' | ')} |`);
  }
  const rx = rs.filter(r => QX.some(q => r.queries?.[q])); // engines that ran the checks Q12..Q23
  if (!rx.length) continue;
  console.log(`\n### ${profile}, Q12 to Q23 (warm median ms; * = the harness builds the answer from several engine calls, see the note; FAIL = wrong answer; n/a = cannot answer; - = not run)\n`);
  console.log(`| engine | extra load s | ${QX.join(' | ')} |`);
  console.log(`|---|---|${QX.map(() => '---').join('|')}|`);
  for (const r of rx) {
    const s = r.extra?.extra_seconds;
    console.log(`| ${r.engine}/${r.variant} | ${s == null ? '-' : fmt(s)} | ${QX.map(q => cell(r, q, '-')).join(' | ')} |`);
  }
}
