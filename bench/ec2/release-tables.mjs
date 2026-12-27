// F21. One row contains both sessions, even when copied without its heading.
import fs from 'node:fs';
import { bestRival, median } from '../fair-summary.mjs';

const profiles = ['small', 'real-wildchat', 'heavy'];
const qids = Array.from({ length: 8 }, (_, i) => 'Q' + (i + 1));
const best = (rows, p, q, rank = 0) => bestRival(rows[p], x => x.q[q]?.[rank]);
const ms = n => Number(n.toPrecision(4));
const mb = n => (n / 1e6).toFixed(1);
const relative = (a, b, low, high) => a === b ? 'equal' : (Math.abs(1 - a / b) * 100).toFixed(2) + '% ' + (a < b ? low : high);
const outcome = (a, b) => a === b ? 'tie' : a < b ? 'win' : 'loss';

// `off` and `on`: the stores of this session with pieces off and on. On is the default of the product (D710).
export function tables({ rows, off, on, plan, headings }) {
  const session = plan.created.slice(0, 10) + ' ' + plan.commit.slice(0, 12) + ' ' + plan.run.slice(-8);
  const dates = session + ' / 2026-12-05';
  const result = [
    '# Release benchmark rows', '',
    'Magpie and the 13 other engines ran in different sessions on separate m7gd.4xlarge machines. ' +
    'The comparisons below describe these samples. Small margins can move between sessions (F21).',
    '', 'The bulk timer ends at close. The disk and query measurements precede merges deferred to a later writer open.',
  ];
  const sizes = [], loads = [];
  for (const p of profiles) {
    const [name, bytes] = bestRival(rows[p], r => r.L, r => r.Lx);
    const [fastest, secs] = bestRival(rows[p], r => r.load);
    sizes.push('| ' + [p, dates, mb(on(p).L), mb(off(p).L), name + ' ' + mb(bytes),
      relative(on(p).L, bytes, 'smaller', 'larger'), relative(off(p).L, bytes, 'smaller', 'larger')].join(' | ') + ' |');
    loads.push('| ' + [p, dates, on(p).load.toFixed(2), off(p).load.toFixed(2), fastest + ' ' + secs.toFixed(2),
      relative(on(p).load, secs, 'less time', 'more time'), relative(off(p).load, secs, 'less time', 'more time')].join(' | ') + ' |');
  }
  for (const [label, data, rival] of [['Published MB at rest', sizes, 'Smallest exact rival'], ['Load seconds', loads, 'Fastest rival']]) {
    result.push('', '### ' + label, '', '| Data | Sessions (Magpie / rivals) | Default (pieces on) | Pieces off | ' + rival + ' | Default vs rival | Pieces off vs rival |',
      '|---|---|---:|---:|---|---|---|', ...data);
  }
  for (const [title, get] of [['Default (pieces on)', on], ['Pieces off', off]]) for (const [i, rank] of ['median', 'p99'].entries()) {
    result.push('', '### ' + title + ', ' + rank + ' ms of seven warm runs', '',
      '| Query | Sessions (Magpie / rivals) | small | real-wildchat | heavy |', '|---|---|---|---|---|');
    for (const q of qids) {
      const cells = profiles.map(p => {
        const [name, v] = best(rows, p, q, i), a = get(p).q[q][i];
        return ms(a) + ' vs ' + ms(v) + ' ' + name + ' **' + outcome(a, v) + '** (' + ms(Math.max(a, v) / Math.min(a, v)) + 'x)';
      });
      result.push('| ' + [headings[q], dates, ...cells].join(' | ') + ' |');
    }
  }
  return result.join('\n') + '\n';
}

// `me` is the store with pieces off: the text of the pages has the numbers of F105, which ran with pieces off.
export function prose({ rows, me, pieces, file, eq, is, other }) {
  const findings = fs.readFileSync('docs/FINDINGS.md', 'utf8');
  const race = findings.slice(findings.indexOf('## F105 '), findings.indexOf('## F106.'));
  const history = file + ' F105 historical limits, ';
  is(history + 'ClickHouse heavy out of memory', /ClickHouse ran out of memory.*on `heavy` for `textindex-pos`/.test(race));
  is(history + 'Doris excluded after unclean shutdown', /Doris:.*UNCLEAN_SHUTDOWN/.test(race));
  is(history + 'Postgres and ParadeDB excluded on WildChat, four spans with a null byte',
    /Postgres and ParadeDB cannot load .*4 spans hold U\+0000/.test(race));
  is(history + 'server caps and full machine', /16 vCPU Graviton3, 64 GiB, local NVMe/.test(race) &&
    /the servers 8 each/.test(race) && race.includes('6 GiB lane'));
  is(history + 'no concurrent queries', race.includes('several queries at once'));
  is(file + ' Q7 on WildChat matches no trace', /^count=0\b/.test(me('real-wildchat').q7Note));
  const verdict = (p, id, side = me, rank = 0) => side(p).q[id][rank] <= best(rows, p, id, rank)[1];
  const ratios = [];
  for (const p of profiles) {
    const [name, t] = bestRival(rows[p], r => r.load);
    const bytes = bestRival(rows[p], r => r.L, r => r.Lx)[1];
    ratios.push(me(p).load / t);
    // These are separate sessions. Show how the previously advertised load times compare, never an A/B speedup.
    const [early, later] = {small: ['11.7', '10.3'], 'real-wildchat': ['8.9', '7.9'], heavy: ['17.9', '10.1']}[p];
    eq(file + ' F155 advertised load seconds vs new session ' + p, early, me(p).load);
    eq(file + ' F160 advertised load seconds vs new session ' + p, later, me(p).load);
    is(file + ' disk summary ' + p, p === 'real-wildchat' ? me(p).L > bytes : me(p).L < bytes);
    is(file + ' load slower than ' + name + ' on ' + p, me(p).load > t);
    is(file + ' scan loads faster on ' + p, other(new RegExp('/duckdb-scan-' + p + '\\.json$')).load < me(p).load);
    for (const q of qids) {
      const expected = ['Q2', 'Q6', 'Q8'].includes(q) || (q === 'Q7' && p !== 'real-wildchat');
      is(file + ' summary ' + p + ' ' + q + ' ' + (expected ? 'win' : 'loss'), verdict(p, q) === expected);
      if (q === 'Q8' && p !== 'real-wildchat') is(file + ' pieces turns Q8 into loss ' + p, verdict(p, q) && !verdict(p, q, pieces));
    }
  }
  eq(file + ' summary slowest load ratio', '4.6', Math.max(...ratios));
  eq(file + ' summary least load ratio', '3.5', Math.min(...ratios));
  for (const [p, percent] of [['small', '4'], ['heavy', '17'], ['real-wildchat', '6.5']]) {
    const b = bestRival(rows[p], r => r.L, r => r.Lx)[1];
    eq(file + ' summary disk percent ' + p, percent, Math.abs(1 - me(p).L / b) * 100);
    if (p === 'heavy') eq(file + ' summary pieces disk percent heavy', '48', 100 * (1 - pieces(p).L / b));
  }
  for (const p of ['heavy', 'real-wildchat']) {
    const oo = rows[p].find(r => r.eng === 'openobserve');
    is(file + ' OpenObserve estimate below Magpie ' + p, !oo.Lx && oo.L < me(p).L);
    if (p === 'real-wildchat') is(file + ' OpenObserve allocation below Magpie', oo.A < me(p).A);
  }
  is(file + ' Q1 and Q3 are losses on all three', profiles.every(p => !verdict(p, 'Q1') && !verdict(p, 'Q3')));
  const b = best(rows, 'heavy', 'Q8')[1], tail = best(rows, 'heavy', 'Q8', 1)[1];
  eq(file + ' Q8 heavy winning margin percent', '2', 100 * (1 - me('heavy').q.Q8[0] / b));
  eq(file + ' Q8 heavy p99', '0.30', me('heavy').q.Q8[1]);
  eq(file + ' Q8 heavy rival p99', '0.30', tail);
  is(file + ' Q8 heavy p99 rounded tie counted as a loss', me('heavy').q.Q8[1] > tail && me('heavy').q.Q8[1].toFixed(2) === tail.toFixed(2));
  is(file + ' one machine and one session for the entire comparison', false);
  is(file + ' single indexing thread describes all bulk work (F155)', false);
  is(file + ' table shows release 0.1.0 and F155/F160 describe the next release', false);
  is(file + ' F155 speedup and 6 to 26 s of later merges measured in this session', false);
  is(file + ' all rival and Magpie numbers in the linked 2026-12-05 results', false);
  is(file + ' ClickHouse older index larger than Magpie on heavy',
    other(/heavy-docker-other-variants\/clickhouse-textindex-heavy\.json$/).L > me('heavy').L);
  is(file + ' stores with no text index can be smaller',
    ['small', 'heavy'].some(p => other(new RegExp('/duckdb-scan-' + p + '\\.json$')).L < me(p).L)
    || other(/\/clickhouse-mastra-real-wildchat\.json$/).L < me('real-wildchat').L);
  is(file + ' eight checked queries on each store', profiles.every(p =>
    qids.every(q => me(p).q[q] && pieces(p).q[q])));
}

// The site also quotes two different scale runs. Check their original files, keeping them out of the new rows.
export function scaleHistory(file, eq, is) {
  const read = p => JSON.parse(fs.readFileSync('results/' + p));
  const { machine, steps } = read('scale-1b-2026-12-05/summary.json');
  const s = steps['1b-1k'], q = s.queries;
  const old = file + ' historical only, F106 ';
  is(old + 'one billion, 17 correct in all 8 runs', s.ok && s.counts_ok && s.queries_ok &&
    s.spans === 1e9 && Object.keys(q).length === 17 && Object.values(q).every(x => x.ok && x.runs === 8));
  is(old + 'c6gd.8xlarge with 32 CPUs', machine.type === 'c6gd.8xlarge' && Number(machine.cpus) === 32);
  eq(old + 'million traces', '86.5', s.traces / 1e6);
  eq(old + 'bytes per span', '786', s.disk.file_bytes / s.spans);
  eq(old + 'disk to raw', '0.79', s.disk.file_bytes / s.raw_bytes);
  eq(old + 'whole trace ms', '7.8', q.Q4.warm_median_ms);
  eq(old + 'newest traces ms', '10.6', q.Q10.warm_median_ms);
  eq(old + 'top 10 users seconds', '19.4', q.Q18.warm_median_ms / 1000);
  eq(old + 'percentiles seconds', '2.5', q.Q14.warm_median_ms / 1000);
  is(old + 'reopen under two seconds', s.reopen.cold.pass && s.reopen.cold.writer.open_ms < 2000);
  eq(old + 'load hours', '14', s.load.seconds / 3600);
  eq(old + 'first thousand spans/s', '41', s.spans_per_s_by_stage[0].spans_per_s / 1000);
  eq(old + 'last thousand spans/s', '11', s.spans_per_s_by_stage.at(-1).spans_per_s / 1000);
  for (const [build, text] of [['aa9acc90fcb5', '2,639'], ['0a48384b4777', '384']]) {
    const times = [1, 2, 3].map(i => {
      const r = read(`anu53-aws-2026-12-10/ab-q-s100m-r${i}-${build}.json`);
      if (!r.ok || !r.queries.Q18.ok) throw new Error('invalid F118 answer');
      return r.queries.Q18.warm_median_ms;
    });
    eq(file + ' historical only, F118 100M Q18 ms ' + build, text, median(times));
  }
  is(file + ' F118 still described as coming with the next release', false);
}
