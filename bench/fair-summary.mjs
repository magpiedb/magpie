// The tables of a fair race (bench/FAIR-RUN.md), per data set and engine (its fair default variant, "The variants"):
// load s, W / A / L at rest (MB = 10^6 bytes), Q1..Q8 p50 and p99 of the 7 warm runs (p99 by nearest rank: the slowest of
// 7), a query that is not `ok` by its status, the manifest codes of the step; then win/lose per column: Magpie against the
// best rival of that column. A rival counts only when its manifest step passed every check (Doris today does not), and for
// L only with an exact L. The latest lane's rows count as rivals too.
// usage: node bench/fair-summary.mjs <results root: holds fair/<M>, fair-latest/<M>, fair-doris/<M>> <M>
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
export const median = a => { const s = [...a].sort((x, y) => x - y); return s.length % 2 ? s[(s.length - 1) / 2] : (s[s.length / 2 - 1] + s[s.length / 2]) / 2; };
export const p99 = a => { const s = [...a].sort((x, y) => x - y); return s[Math.min(s.length - 1, Math.ceil(0.99 * s.length) - 1)]; };
// The best rival of a column: the lowest value among the rows that are not Magpie, whose step passed, and that `ok` accepts.
export const bestRival = (rows, get, ok = () => true) => rows.filter(r => r.eng !== 'magpie' && r.codes === 'OK' && ok(r))
  .map(r => [r.name, get(r)]).filter(([, v]) => v != null).sort((a, b) => a[1] - b[1])[0] ?? null;
const main = (root, M) => {
const DEF = { magpie: 'zstd9-b1048576', sqlite: 'fts5-disk', duckdb: 'fts-art-full', tantivy: 'fair-lz4', lancedb: 'default', chdb: 'textindex-fsync',
  clickhouse: 'textindex-pos', quickwit: 'default', greptimedb: 'fulltext-sync', postgres: 'gin', paradedb: 'bm25', elasticsearch: 'default', doris: 'inverted', openobserve: 'fts' };
const Q = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
const dirs = [['', path.join(root, 'fair', M)], ['latest ', path.join(root, 'fair-latest', M)], ['', path.join(root, 'fair-doris', M)]];
const manifests = [];
for (const [, d] of dirs) for (const f of (fs.existsSync(d) ? fs.readdirSync(d) : []).filter(f => f.startsWith('manifest-'))) manifests.push(JSON.parse(fs.readFileSync(path.join(d, f), 'utf8')));
const codesOf = (profile, step, lane) => { const m = manifests.find(x => x.profile === profile && (x.lane ?? 'pinned') === lane && x.planned.includes(step)); const s = m?.steps?.find(x => x.step === step); return s ? (s.codes.length ? s.codes.join('+') : 'OK') : 'NO MANIFEST'; };
const med = median;
const fmtMs = x => x == null ? '-' : x < 1 ? x.toFixed(2) : x < 100 ? x.toFixed(1) : Math.round(x).toLocaleString('en-US');
const fmtB = x => x == null ? '-' : (x / 1e6).toFixed(1);
const out = [];
for (const profile of ['dev', 'small', 'real-wildchat', 'heavy']) {
  const rows = [];
  for (const [label, d] of dirs) {
    if (!fs.existsSync(d)) continue;
    for (const [eng, v] of Object.entries(DEF)) {
      const f = path.join(d, `${eng}-${v}-${profile}.json`);
      if (!fs.existsSync(f)) continue;
      const r = JSON.parse(fs.readFileSync(f, 'utf8'));
      const head = r.disk_inventory?.snapshots?.[0];
      const lane = label ? 'latest' : 'pinned';
      const q = Object.fromEntries(Q.map(id => { const x = r.queries?.[id]; return [id, x?.status === 'ok' && x.ok === true ? { p50: med(x.warm_ms), p99: p99(x.warm_ms), cold: x.cold_ms } : { status: x?.status ?? 'missing' }]; }));
      rows.push({ name: `${label}${eng}/${v}`, eng, lane, version: r.version ?? null, load: r.ingest_seconds, W: head?.folder_file_bytes?.bytes ?? null, A: head?.folder_allocated_bytes?.bytes ?? null,
        L: head?.published_file_bytes?.bytes ?? null, Lx: head?.published_file_bytes?.exact, q, codes: codesOf(profile, `${eng}:${v}`, lane) });
    }
  }
  if (!rows.length) continue;
  out.push(`\n### ${profile}\n\n| engine | manifest | load s | W MB | A MB | L MB | ${Q.map(id => `${id} p50/p99 ms`).join(' | ')} |\n|---|---|---:|---:|---:|---:|${Q.map(() => '---:').join('|')}|`);
  for (const r of rows) out.push(`| ${r.name} | ${r.codes} | ${r.load?.toFixed(1) ?? '-'} | ${fmtB(r.W)} | ${fmtB(r.A)} | ${fmtB(r.L)}${r.L != null && r.Lx === false ? '~' : ''} | ${Q.map(id => r.q[id].p50 != null ? `${fmtMs(r.q[id].p50)} / ${fmtMs(r.q[id].p99)}` : r.q[id].status.toUpperCase()).join(' | ')} |`);
  // win/lose: Magpie (pinned) against the best rival (pinned and latest, any engine) per column; a rival counts only with
  // a right answer (ok) and, for L, only an exact L.
  const mg = rows.find(r => r.eng === 'magpie' && r.lane === 'pinned');
  if (mg) {
    const col = (name, get, ok = () => true) => {
      const mv = get(mg); const best = bestRival(rows, get, ok);
      if (mv == null || !best) return `${name}: -`;
      const [bn, bv] = best;
      return `${name}: ${mv <= bv ? 'WIN' : 'LOSE'} (Magpie ${typeof mv === 'number' && mv > 1e5 ? fmtB(mv) + ' MB' : fmtMs(mv)}, best rival ${bn} ${typeof bv === 'number' && bv > 1e5 ? fmtB(bv) + ' MB' : fmtMs(bv)}, ${(mv / bv).toFixed(2)}x)`;
    };
    out.push(`\nMagpie against the best rival per column (${profile}):`);
    out.push('- ' + [col('load', r => r.load), col('W', r => r.W), col('A', r => r.A), col('L (exact only)', r => r.L, r => r.Lx === true)].join('\n- '));
    for (const id of Q) out.push(`- ${col(`${id} p50`, r => r.q[id].p50)}; ${col(`${id} p99`, r => r.q[id].p99)}`);
  }
}
return out.join('\n');
};
export { main as summary };
const isMain = (() => { try { return !!process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url)); } catch { return false; } })();
if (isMain) console.log(main(...process.argv.slice(2)));
