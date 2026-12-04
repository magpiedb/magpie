// Print one markdown table per profile from results/*.json. usage: node bench/report.mjs [profile]
import fs from 'node:fs';
import path from 'node:path';
import { createHash } from 'node:crypto';
import { DISK_CONTRACT, atRest } from './fair-disk.mjs';

const home = path.resolve(import.meta.dirname, '../results');
const dir = process.env.RESULTS ?? home; // RESULTS: another folder, for checks
const only = process.argv[2];
// The result files written before every record had a status, pinned by their sha256 (bench/report-legacy.json). The
// old rule is for the pinned name in the repo's own results/ only: a copy elsewhere or under another name is a new file.
const LEGACY = JSON.parse(fs.readFileSync(path.join(import.meta.dirname, 'report-legacy.json'), 'utf8')).files;
const inHome = fs.realpathSync(dir) === fs.realpathSync(home);
const read = f => {
  const buf = fs.readFileSync(path.join(dir, f));
  const r = JSON.parse(buf);
  const pin = LEGACY[createHash('sha256').update(buf).digest('hex')];
  Object.defineProperty(r, 'legacy', { value: inHome && pin?.file === f ? pin : null });
  return r;
};
const all = fs.readdirSync(dir).filter(f => f.endsWith('.json') && !f.startsWith('deep-') && !f.startsWith('stress-') && !f.startsWith('scale-')).map(read).filter(r => r.engine && r.profile); // engine runs only (not s3-*, ...)
const med = a => [...a].sort((x, y) => x - y)[a.length >> 1];
const fmt = n => (n >= 100 ? Math.round(n).toLocaleString('en-US') : n >= 10 ? n.toFixed(1) : n.toFixed(2));
const QS = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
const QX = ['Q12', 'Q13', 'Q14', 'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23']; // after the extra load (SPEC)
// n/a only for a query its harness declared unsupported: `status: 'unsupported'` (bench/fair.mjs runQueries), never
// from the text of a note (an error message can say "not supported" too). Every record of a new file must have a status,
// and a new file must have every Q1..Q8: else FAIL. Only the old files pinned by sha256 in bench/report-legacy.json are
// read by the old rule (no status; n/a for the cells listed with them): a new file never inherits it, even with the
// same engine and variant.
const cell = (r, q, missing) => {
  const x = r.queries?.[q];
  if (r.legacy) {
    if (!x) return missing;
    if (r.legacy.unsupported.includes(q)) return 'n/a';
    return x.ok === true ? fmt(med(x.warm_ms)) + (x.client_side ? '*' : '') : 'FAIL';
  }
  if (!x) return QS.includes(q) ? 'FAIL' : missing;
  if (x.status === 'unsupported') return 'n/a';
  if (x.status !== 'ok' || x.ok !== true) return 'FAIL';
  return fmt(med(x.warm_ms)) + (x.client_side ? '*' : '');
};

for (const profile of [...new Set(all.map(r => r.profile))].sort()) {
  if (only && profile !== only) continue;
  const rs = all.filter(r => r.profile === profile).sort((a, b) => `${a.engine}${a.variant}`.localeCompare(`${b.engine}${b.variant}`));
  console.log(`\n### ${profile} (warm median ms; FAIL = wrong answer; n/a = cannot answer)\n`);
  // Disk columns, each / raw bytes, '-' when a file has no such number:
  //   legacy disk: the old single number (disk_bytes); what it counts differs by engine: never compare it between engines.
  //   old live, old store: the two numbers of the first fair harness (before bench/fair-disk.mjs); shown only for files that have them.
  //   files, alloc, published: the three sizes of the disk contract (bench/fair-disk.mjs, bench/FAIR-RUN.md "Disk"):
  //   folder_file_bytes, folder_allocated_bytes, published_file_bytes ('~' = an API figure, not exact file lengths).
  //   Read from the first snapshot only (one source, review RB3), and only for a file of the current contract whose first
  //   snapshot is at rest (load process exited, server stopped, review RB5): another state shows '-', never a number here.
  const ratio = (n, r) => (n == null ? '-' : (n / r.raw_bytes).toFixed(2));
  const oldPair = rs.some(r => r.disk_live_bytes != null || r.disk_store_bytes != null);
  const head = r => (r.disk_contract === DISK_CONTRACT && atRest(r.disk_inventory?.snapshots?.[0]) ? r.disk_inventory.snapshots[0] : null);
  const contract = rs.some(r => r.disk_contract);
  const sized = (k, r) => (head(r) ? ratio(head(r)[k].bytes, r) : '-');
  const heads = ['legacy disk / raw', ...(oldPair ? ['old live / raw', 'old store / raw'] : []), ...(contract ? ['files / raw', 'alloc / raw', 'published / raw'] : [])];
  console.log(`| engine | ingest s | spans/s | ${heads.join(' | ')} | ack | ${QS.join(' | ')} |`);
  console.log(`|---|---|---|${heads.map(() => '---').join('|')}|---|${QS.map(() => '---').join('|')}|`);
  for (const r of rs) {
    const cells = QS.map(q => cell(r, q, 'n/a'));
    const disk = [ratio(r.disk_bytes, r), ...(oldPair ? [ratio(r.disk_live_bytes, r), ratio(r.disk_store_bytes, r)] : []),
      ...(contract ? [sized('folder_file_bytes', r), sized('folder_allocated_bytes', r), sized('published_file_bytes', r) + (head(r)?.published_file_bytes.exact === false ? '~' : '')] : [])];
    console.log(`| ${r.engine}/${r.variant} | ${fmt(r.ingest_seconds)} | ${Math.round(r.ingest_spans_per_sec).toLocaleString('en-US')} | ${disk.join(' | ')} | ${r.durability ?? '-'} | ${cells.join(' | ')} |`);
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
