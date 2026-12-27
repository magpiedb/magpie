// Every number of the benchmark tables and bullets in docs-site/benchmarks.mdx, and of the short table in README.md,
// calculated again from the raw result files of the race (docs/FINDINGS.md F105). Exit 1 when a number in the text is not the number of the files.
// usage: node bench/readme-check.mjs [<M>]   (M: the folder name of the race, default m7gd.4xlarge-2026-12-05)
import fs from 'node:fs';
import path from 'node:path';
import { median, p99, bestRival } from './fair-summary.mjs';
import { createHash } from 'node:crypto';
import { tables as releaseTables, prose, scaleHistory } from './ec2/release-tables.mjs';
// --preflight validates historical inputs and wording before up spends anything.
// --release <verified out> <report folder> is called by release.py after its full session checks.
const preflight = process.argv[2] === '--preflight';
const release = preflight || process.argv[2] === '--release';
const M = (release ? undefined : process.argv[2]) ?? 'm7gd.4xlarge-2026-12-05';
const fresh = process.argv[3], report = process.argv[4];
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const session = release && !preflight && JSON.parse(fs.readFileSync(path.join(fresh, 'session.json')));
const audit = [], headings = {};
if (release && !preflight && (session.plan.dry !== false || !session.plan.commit)) throw new Error('no release session');
const magpie = (p, on = false) => release
  ? path.join(preflight ? path.join('results/fair', M) : path.join(fresh, 'fair'), on ? 'pieces-on' : '', 'magpie-zstd9-b1048576' + (on ? '-pieces' : '') + '-' + p + '.json')
  : 'results/fair/' + M + '/magpie-zstd9-b1048576-' + p + '.json';
// A failed sibling step (ClickHouse on heavy) does not invalidate an accepted row.
function accepted(f, r) {
  const dir = path.dirname(f), file = path.basename(f);
  const m = fs.readdirSync(dir).filter(x => x.startsWith('manifest-')).map(x => JSON.parse(fs.readFileSync(path.join(dir, x))))
    .find(m => m.run_id === r.fair_run?.run_id && m.profile === r.profile);
  const step = m?.steps?.find(x => x.result_file === file);
  if (!step || m.config_sha256 !== r.fair_run.config_sha256 || step.exit !== 0 || step.codes.length || step.result_sha256 !== digest(fs.readFileSync(f)) ||
      m.untimed || (r.engine === 'magpie' && (!m.summary.publishable || (!preflight && session.files[path.relative(fresh, f)] !== step.result_sha256))))
    throw new Error('unverified ' + f);
}
const DEF = { magpie: 'zstd9-b1048576', sqlite: 'fts5-disk', duckdb: 'fts-art-full', tantivy: 'fair-lz4', lancedb: 'default', chdb: 'textindex-fsync',
  clickhouse: 'textindex-pos', quickwit: 'default', greptimedb: 'fulltext-sync', postgres: 'gin', paradedb: 'bm25', elasticsearch: 'default', openobserve: 'fts' };
const NAME = { sqlite: 'SQLite', duckdb: 'DuckDB', tantivy: 'Tantivy', chdb: 'chDB', quickwit: 'Quickwit', postgres: 'Postgres', openobserve: 'OpenObserve' };
const Q = ['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'];
const row = (f, name, eng) => {
  if (!fs.existsSync(f)) return null;
  const r = JSON.parse(fs.readFileSync(f, 'utf8')), s = r.disk_inventory.snapshots[0];
  if (release) accepted(f, r);
  return { name, eng, codes: 'OK', q7Note: r.queries.Q7?.note, load: r.ingest_seconds, A: s.folder_allocated_bytes.bytes, L: s.published_file_bytes.bytes, Lx: s.published_file_bytes.exact !== false,
    q: Object.fromEntries(Q.map(id => { const x = r.queries[id]; return [id, x?.status === 'ok' && x.ok === true ? [median(x.warm_ms), p99(x.warm_ms)] : null]; })) };
};
// Doris never counts (its stop is not clean), so it is not in DEF; the manifests are checked by fair-summary.mjs.
const rows = {};
for (const p of ['small', 'real-wildchat', 'heavy']) {
  rows[p] = [];
  for (const [e, v] of Object.entries(DEF)) for (const [lane, label] of [['fair', ''], ['fair-latest', ' latest']]) {
    if (e === 'magpie' && label) continue;
    const r = row(e === 'magpie' ? magpie(p) : `results/${lane}/${M}/${e}-${v}-${p}.json`, (NAME[e] ?? e) + label, e);
    // The only absent headline variants in the archived sessions are the three documented failures.
    const planned = !label || ['postgres', 'greptimedb', 'lancedb'].includes(e);
    const failed = (p === 'real-wildchat' && ['postgres', 'paradedb'].includes(e)) || (p === 'heavy' && e === 'clickhouse');
    if (release && !!r !== (planned && !failed)) throw new Error(`unexpected rival coverage ${lane} ${e} ${p}`);
    if (r) rows[p].push(r);
  }
}
// `me` is Magpie with pieces OFF, as in the tables of the pages (F105; off was the default then). `pieces` is with pieces
// on, the default since D710: the release tables call that one the default.
const me = p => rows[p].find(r => r.eng === 'magpie');
const find = re => { const hit = [], walk = d => { for (const f of fs.readdirSync(d, { withFileTypes: true })) { const x = path.join(d, f.name); if (f.isDirectory()) walk(x); else if (re.test(x)) hit.push(x); } };
  walk(`results/fair/${M}`); walk(`results/fair-latest/${M}`); return hit.sort((a, b) => a.length - b.length)[0]; };
const other = (re) => { const f = find(re); if (!f) throw new Error(`no file ${re}`); return row(f, f, '-'); };
const pieces = p => { if (release) return row(magpie(p, true), 'Magpie pieces', 'magpie'); const f = find(new RegExp(`/pieces-on/.*magpie-[^/]*${p}\\.json$`)) ?? find(new RegExp(`/magpie-[^/]*pieces[^/]*-${p}\\.json$`)); if (!f) throw new Error(`no pieces file for ${p}`); return row(f, f, 'magpie'); };
let checked = 0; const wrong = [];
const num = s => Number(s.replace(/,/g, ''));
// A number in the text is right when the exact value, rounded to the digits of the text, is that number.
const eq = (what, text, exact) => { checked++; const d = (text.split('.')[1] ?? '').length; const match = Number(exact.toFixed(d)) === num(text);
  if (release) audit.push([match ? 'still true' : 'changed', what, text, exact.toFixed(d)]);
  if (!match) wrong.push(`${what}: the text says ${text}, the files say ${exact}`); };
const is = (what, ok) => { checked++; if (release) audit.push([ok ? 'still true' : 'false now', what, 'true', String(ok)]); if (!ok) wrong.push(what); };
const DATA = ['small', 'real-wildchat', 'heavy'];
{ // README.md has one short table and one sentence; every other number is in the docs.
  const file = 'README.md', t = fs.readFileSync(file, 'utf8'), section = t.slice(t.indexOf('## Performance'), t.indexOf('## Learn more'));
  if (release && digest(section) !== '661909aa2b350cfb3c93a5767cea034f4e86c339d1286dd438ae6a1b37ee237d')
    throw new Error(file + ' benchmark wording changed, review the audit patterns first');
  const q = (id, p) => me(p).q[id][0], rival = (id, p) => bestRival(rows[p], r => r.q[id]?.[0])[1];
  const size = p => bestRival(rows[p], r => r.L, r => r.Lx)[1];
  const all = f => { const v = DATA.map(f).sort((x, y) => x - y); return [v[0], v[2]]; };
  const line = (re, ...want) => { const m = section.match(re); if (!m) { is(`${file}: the line ${re} is not there`, false); return; } want.forEach((v, i) => eq(`${file} ${m[0].slice(0, 60)}... (${i + 1})`, m[i + 1], v)); };
  line(/\| Token sums per model \| \*\*([\d.]+)x to ([\d.]+)x faster\*\*/, ...all(p => rival('Q6', p) / q('Q6', p)));
  line(/\| The 50 newest spans with a common word \| \*\*([\d.]+)x to ([\d.]+)x faster\*\*/, ...all(p => rival('Q2', p) / q('Q2', p)));
  line(/\| Disk \| \*\*([\d.]+)% and ([\d.]+)% smaller\*\* on two, ([\d.]+)% larger on one/,
    ...['small', 'heavy'].map(p => (1 - me(p).L / size(p)) * 100), (me('real-wildchat').L / size('real-wildchat') - 1) * 100);
  line(/\| Read one whole run \| \*\*Slower\*\*: ([\d.]+) to ([\d.]+) ms, the best engine ([\d.]+) to ([\d.]+) ms/, ...all(p => q('Q4', p)), ...all(p => rival('Q4', p)));
  line(/\| Load \| \*\*Slower\*\*: ([\d.]+)x to ([\d.]+)x with the build before 0\.1\.0/, ...all(p => me(p).load / bestRival(rows[p], r => r.load)[1]));
  const wins = id => DATA.filter(p => q(id, p) <= rival(id, p)).length;
  is(`${file}: the fastest in 3 queries on every data set`, Q.filter(id => wins(id) === 3).length === 3);
  is(`${file}: and in 1 more on two data sets`, Q.filter(id => wins(id) === 2).length === 1 && Q.filter(id => wins(id) === 1).length === 0);
  if (release) is(`${file}: "measured with a development build of 0.1.0", "0.2.0 loads 3 to 7 times as fast"`, false);
}
{
  const file = 'docs-site/benchmarks.mdx';
  const t = fs.readFileSync(file, 'utf8'), lines = t.split('\n');
  if (release) {
    // Stop if new wording might have fallen outside the audited set of claims.
    if (digest(t.slice(0, t.indexOf('## One billion'))) !== 'ac68058aa76a599b6269d7fa62aa7ee21ab2c2992fee76076ddd78259b631976') throw new Error(file + ' benchmark wording changed, review the audit patterns first');
    prose({rows, me, pieces, file, eq, is, other});
    if (digest(t.slice(t.indexOf('## One billion'), t.indexOf('## Run it yourself'))) !==
        'f7a2f2f158b9f906477e7cfc839fdba10dd224a4256995c4844d5020fe3256fc')
      throw new Error('Review the scale claims before running');
    scaleHistory(file, eq, is);
  }
  const cells = l => l.split('|').slice(1, -1).map(x => x.trim());
  const table = h => { const i = lines.findIndex(l => l.startsWith(h)); if (i < 0) throw new Error(`${file}: no table ${h}`); const out = []; for (let k = i + 2; lines[k]?.startsWith('|'); k++) out.push(cells(lines[k])); return out; };
  const tables = lines.map((l, i) => [l, i]).filter(([l]) => /^\| data set \|.*pieces on/.test(l)).map(([, i]) => { const out = []; for (let k = i + 2; lines[k]?.startsWith('|'); k++) out.push(cells(lines[k])); return out; });
  is(`${file}: two tables by data set`, tables.length === 2);
  const [disk, load] = tables;
  for (const [ds, off, on, best, say] of disk) {
    const p = ds.replaceAll('`', ''), w = `${file} disk ${p}`, b = bestRival(rows[p], r => r.L, r => r.Lx);
    eq(`${w} Magpie`, off, me(p).L / 1e6); eq(`${w} pieces`, on, pieces(p).L / 1e6);
    is(`${w}: the best rival is ${b[0]}`, best.startsWith(b[0])); eq(`${w} rival`, best.split(' ').pop(), b[1] / 1e6);
    const r = me(p).L / b[1]; eq(`${w} percent`, say.match(/([\d.]+)%/)[1], Math.abs(1 - r) * 100); is(`${w}: smaller or larger`, /smaller/.test(say.split('(')[0]) === r < 1);
    const on48 = say.match(/pieces on: ([\d.]+)%/); if (on48) eq(`${w} percent, pieces`, on48[1], (1 - pieces(p).L / b[1]) * 100);
  }
  for (const [ds, off, on, best, say] of load) {
    const p = ds.replaceAll('`', ''), w = `${file} load ${p}`, b = bestRival(rows[p], r => r.load);
    eq(`${w} Magpie`, off, me(p).load); eq(`${w} pieces`, on, pieces(p).load); is(`${w}: the best rival is ${b[0]}`, best.startsWith(b[0]));
    eq(`${w} rival`, best.split(' ').pop(), b[1]); eq(`${w} times`, say.match(/([\d.]+)x/)[1], me(p).load / b[1]);
  }
  const ql = lines.filter(l => /^\| Q\d /.test(l)); is(`${file}: 8 query rows`, ql.length === 8);
  for (const l of ql) {
    const [head, ...c] = cells(l), id = head.slice(0, 2);
    headings[id] = head;
    ['small', 'real-wildchat', 'heavy'].forEach((p, i) => {
      const w = `${file} ${id} ${p}`, m = c[i].match(/^([\d.,]+) vs ([\d.,]+) ([A-Za-z]+)[^:]*: \*\*(win|loss)\*\*/); if (!m) { is(`${w}: cell not read: ${c[i]}`, false); return; }
      const v = me(p).q[id][0], b = bestRival(rows[p], r => r.q[id]?.[0]);
      eq(`${w} Magpie`, m[1], v); eq(`${w} rival`, m[2], b[1]); is(`${w}: the best rival is ${b[0]}`, b[0].startsWith(m[3])); is(`${w}: ${m[4]}`, (m[4] === 'win') === (v <= b[1]));
      const x = c[i].match(/\(([\d.]+)x\)/); if (x) eq(`${w} times`, x[1], m[4] === 'win' ? b[1] / v : v / b[1]);
      // The bullet "p99 gives the same result in every cell but Q8 on heavy".
      const bp = bestRival(rows[p], r => r.q[id]?.[1]);
      const exception = id === 'Q8' && p === 'heavy';
      const p99Wins = me(p).q[id][1] <= bp[1];
      if (release) is(`${w}: p99 ${exception ? 'changes' : 'keeps'} the median verdict`, (p99Wins === (v <= b[1])) !== exception);
      else is(`${w}: the p99 gives the same result`, p99Wins === (m[4] === 'win') || exception);
    });
  }
  // The bullets. Each number by its words, so that a changed line is found.
  const b = (re, ...want) => { const m = t.match(re); if (!m) { is(`${file}: the line ${re} is not there`, false); return; } want.forEach((v, i) => eq(`${file} ${m[0].slice(0, 70)}... (${i + 1})`, m[i + 1], v)); };
  const oo = p => rows[p].find(r => r.eng === 'openobserve'), ch = other(/heavy-docker-other-variants\/clickhouse-textindex-heavy\.json$/);
  b(/~([\d.,]+) MB on `heavy` and ~([\d.,]+) MB on `real-wildchat`/, oo('heavy').L / 1e6, oo('real-wildchat').L / 1e6);
  b(/really allocated \(([\d.]+) MB\) are also under Magpie's \(([\d.]+) MB\)/, oo('real-wildchat').A / 1e6, me('real-wildchat').A / 1e6);
  b(/needs ([\d.,]+) MB there \(Magpie (\d+)% smaller\)/, ch.L / 1e6, (1 - me('heavy').L / ch.L) * 100);
  const scan = p => other(new RegExp(`/duckdb-scan-${p}\\.json$`)), cm = other(/\/clickhouse-mastra-real-wildchat\.json$/);
  b(/`duckdb\/scan`: ([\d.]+) MB on `small`, ([\d.]+) MB on `heavy`\)/, scan('small').L / 1e6, scan('heavy').L / 1e6);
  b(/`clickhouse\/mastra` in the tables: ([\d.]+) MB/, cm.L / 1e6);
  const q1 = [scan('small'), scan('heavy'), cm].map(r => r.q.Q1[0] / 1000).sort((x, y) => x - y);
  b(/take ([\d.]+) to ([\d.]+) seconds to find a word/, q1[0], q1[2]);
  b(/`duckdb\/scan`: ([\d.]+) s on `small`, ([\d.]+) s on `real-wildchat`, ([\d.]+) s on `heavy`/, scan('small').load, scan('real-wildchat').load, scan('heavy').load);
  b(/Q8 becomes a loss on `small` \(([\d.]+) ms\) and on `heavy` \(([\d.]+) ms\), and Q4 on `heavy` takes ([\d.]+) ms/, pieces('small').q.Q8[0], pieces('heavy').q.Q8[0], pieces('heavy').q.Q4[0]);
  for (const p of ['small', 'real-wildchat', 'heavy']) for (const id of Q) {
    const best = bestRival(rows[p], r => r.q[id]?.[0])[1], was = me(p).q[id][0] <= best, now = pieces(p).q[id][0] <= best;
    if (!release || id !== 'Q8' || p === 'real-wildchat')
      is(`${file}: "every other win and loss stays" with pieces on, ${id} ${p}`, was === now || (id === 'Q8' && p !== 'real-wildchat'));
  }
  const gap = ['Q1', 'Q3'].flatMap(id => ['small', 'real-wildchat', 'heavy'].map(p => me(p).q[id][0] - bestRival(rows[p], r => r.q[id]?.[0])[1])).sort((x, y) => x - y);
  b(/The Q1 and Q3 losses are ([\d.]+) to ([\d.]+) ms/, gap[0], gap[5]);
  const m1 = p => other(new RegExp(`/tantivy-merged1-${p}\\.json$`));
  is(`${file}: merged Tantivy is faster on Q2 and on Q8 (real-wildchat, heavy)`, ['small', 'real-wildchat', 'heavy'].every(p => m1(p).q.Q2[0] < me(p).q.Q2[0]) && ['real-wildchat', 'heavy'].every(p => m1(p).q.Q8[0] < me(p).q.Q8[0]) && !(m1('small').q.Q8[0] < me('small').q.Q8[0]));
  for (const p of ['small', 'real-wildchat', 'heavy']) {   // the line "Data: `small` (809,982 spans, 1.13 GB of ..."
    const r = JSON.parse(fs.readFileSync(magpie(p), 'utf8'));
    b(new RegExp(`\`${p}\` \\(([\\d,]+) (?:large )?spans, ([\\d.]+) GB`), r.spans, r.raw_bytes / 1e9);
  }
}
if (preflight) {
  console.log('Race inputs and claim patterns verified');
  process.exit(0);
}
if (release) {
  fs.mkdirSync(report, { recursive: true });
  fs.writeFileSync(path.join(report, 'ROWS.md'), releaseTables({rows, off: me, on: pieces, plan: session.plan, headings}));
  fs.writeFileSync(path.join(report, 'claims.tsv'), [['status', 'benchmark claim', 'old', 'new'], ...audit].map(x => x.join('\t')).join('\n') + '\n');
  console.log(checked + ' checks, ' + wrong.length + ' claims need editing. Read claims.tsv and ROWS.md in ' + report);
  process.exit(0);
}
for (const x of wrong) console.log('WRONG', x);
console.log(`${checked} checks, ${wrong.length} wrong`);
process.exit(wrong.length ? 1 : 0);
