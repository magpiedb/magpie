// The other tables of F-G-1, from the files of one folder: live writes (server-live.jsonl, lib-live.jsonl), the import
// (import.jsonl), the open after a hard stop (replay.jsonl), queries over many traces (traces.jsonl).
// usage: node results/anu131-groups/scripts/rest.mjs <folder>
import fs from 'node:fs';
const dir = process.argv[2];
const read = (f) => (fs.existsSync(`${dir}/${f}`) ? fs.readFileSync(`${dir}/${f}`, 'utf8').trim().split('\n').map((l) => JSON.parse(l)) : []);
const median = (xs) => { const s = xs.filter(Number.isFinite).sort((a, b) => a - b), n = s.length; return n ? (s[(n - 1) >> 1] + s[n >> 1]) / 2 : NaN; };
const names = { main: 'main before D531', main2: 'main', groups: 'new' }, builds = ['main', 'main2', 'groups'];
const table = (head, rows) => { if (rows.length) console.log(`| ${head.join(' | ')} |\n|${head.map(() => '---|').join('')}\n${rows.map((r) => `| ${r.join(' | ')} |`).join('\n')}\n`); };
const all = (xs, d) => median(xs).toFixed(d) + (xs.length > 1 ? ` (${xs.map((x) => x.toFixed(d)).join(', ')})` : '');

const server = read('server-live.jsonl'), of = (rows, b) => rows.filter((r) => r.label.replace(/-\d+$/, '') === b);
table(['a server, live', 'CPU s for 60 s at 160 requests/s', 'write p50, ms', 'write p99', 'search p50', 'traces p50', 'sum p50', 'as fast as it answers, MB/s'],
  builds.filter((b) => of(server, b).length).map((b) => { const r = of(server, b); return [names[b], all(r.map((x) => x.fixed_rate_cpu_s), 1), all(r.map((x) => x.write_ms.p50), 3), all(r.map((x) => x.write_ms.p99), 3),
    ...['search', 'find', 'aggregate'].map((q) => all(r.map((x) => x.query_ms[q].p50), 3)), all(r.map((x) => x.full_speed.mb_per_s), 1)]; }));
const lib = read('lib-live.jsonl');
for (const d of ['none', 'os'])
  table([`the library, live, log ${d === 'none' ? 'off' : 'on'}`, 's', 'CPU s', 'segments', 'disk, MB'],
    builds.map((b) => of(lib, b).filter((r) => r.durability === d)).filter((r) => r.length).map((r) => [names[r[0].label.replace(/-\d+$/, '')], all(r.map((x) => x.ingest_seconds), 1), all(r.map((x) => x.cpu_s), 1), r.map((x) => x.segments).join(', '), all(r.map((x) => x.disk_bytes / 1e6), 1)]));

const imports = read('import.jsonl'), runs = imports.filter((r) => r.label);
const kinds = [...new Set(runs.map((r) => r.label.replace(/^import\d+-/, '')))];
table(['import', 'flags', 's (wall)', 'own memory, MiB', 'CPU s', 'spans in the store'], kinds.map((k) => { const r = runs.filter((x) => x.label.replace(/^import\d+-/, '') === k);
  return [k, r[0].flags || '-', all(r.map((x) => x.wall_s), 1), all(r.map((x) => x.peak_anon_bytes / 2 ** 20), 0), all(r.map((x) => x.user_s), 0), [...new Set(r.map((x) => x.in_store))].join(', ')]; }));
// The export that was the input has no prices; an import puts the cost on a span with tokens and none (the built-in prices),
// so the exports of the imports are compared with each other.
const digests = imports.filter((r) => r.digest), made = digests.filter((r) => r.digest !== 'the export itself');
if (made.length) console.log(`exports after an import: ${made.map((r) => `${r.digest}: ${r.lines_and_hash}`).join('\n  ')}\n  all the same: ${new Set(made.map((r) => r.lines_and_hash)).size === 1}\n`);

table(['open after a hard stop', 'build', 'opened by', 'killed after, s', 'log, MB', 'open, s', 'own memory, MiB', 'spans'], read('replay.jsonl').map((r) => [r.set, names[r.bin], r.opened_by ?? 'a server', r.killed_after_s, (r.log_bytes / 1e6).toFixed(0), (r.result?.open_seconds ?? r.open_ms / 1000).toFixed(1), (r.peak_anon_bytes / 2 ** 20).toFixed(0), r.result?.spans ?? r.spans.count]));

const traces = read('traces.jsonl');
for (const set of [...new Set(traces.map((r) => r.set))]) {
  const rows = traces.filter((r) => r.set === set), stores = [...new Set(rows.map((r) => r.store))];
  table([set, 'segments', 'Q4 over 1,000 traces: median, ms', 'mean, ms', 'median of 20 traces: least to most', ...['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'].map((q) => `${q} p50`)], stores.map((s) => { const r = rows.filter((x) => x.store === s), m = (f) => median(r.map(f));
    return [s, m((x) => x.traces.segments), m((x) => x.traces.median_ms).toFixed(3), m((x) => x.traces.mean_ms).toFixed(3), `${m((x) => x.traces.medians_of_20.least).toFixed(3)} to ${m((x) => x.traces.medians_of_20.most).toFixed(3)}`, ...['Q1', 'Q2', 'Q3', 'Q4', 'Q5', 'Q6', 'Q7', 'Q8'].map((q) => m((x) => x.p50_ms[q]).toPrecision(3))]; }));
}
