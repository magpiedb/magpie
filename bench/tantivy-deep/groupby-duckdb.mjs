// DuckDB side of the groupby experiment: same four answers from an in-memory table, compared with tantivy's.
// usage: node groupby-duckdb.mjs <data_dir> <result.json written by `tantivy-deep groupby`>
// Adds `duckdb` (times) and `equal` to the result file. Exit code 1 if any answer differs.
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import assert from 'node:assert';

const [dataDir, resultFile] = process.argv.slice(2);
// @duckdb/node-api is installed at the repo root, not in this folder
const require = createRequire(path.resolve(import.meta.dirname, '../../package.json'));
const { DuckDBInstance } = require('@duckdb/node-api');
const result = JSON.parse(fs.readFileSync(resultFile, 'utf8'));
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
const { COMMON } = truth.needles;
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

const db = await DuckDBInstance.create(':memory:');
const c = await db.connect();
const t0 = process.hrtime.bigint();
// only the columns the four questions need; input and output are there for (d)
await c.run(`create table spans as select * from read_json('${path.join(dataDir, 'spans.ndjson')}', format='newline_delimited',
  maximum_object_size=16777216,
  columns={traceId:'VARCHAR', userId:'VARCHAR', startedAt:'BIGINT', inputTokens:'BIGINT', outputTokens:'BIGINT', input:'VARCHAR', output:'VARCHAR'})`);
const loadSeconds = ms(t0) / 1000;
const rows = async sql => (await c.runAndReadAll(sql)).getRowsJson();
const threads = Number((await rows(`select current_setting('threads')`))[0][0]);

const has = col => `regexp_matches(${col}, '(^|[^a-z])${COMMON}([^a-z]|$)')`; // same whole-word regex as bench/duckdb (scan)
const filter = `(${has('input')} or ${has('output')})`;
const tok = 'sum(inputTokens + outputTokens)::BIGINT';
const map = r => Object.fromEntries(r.map(([k, v]) => [String(k), Number(v)]));
const Q = {
  a: [`select userId, ${tok} from spans group by 1`, map],
  b: [`select traceId, ${tok} s from spans group by 1 order by s desc, traceId asc limit 50`, r => r.map(([k, v]) => [k, Number(v)])],
  c: [`select startedAt // 86400000, count(*) from spans group by 1`, map],
  d: [`select userId, ${tok} from spans where ${filter} group by 1`, map],
  d_filter_only: [`select count(*) from spans where ${filter}`, r => Number(r[0][0])],
};

const duckdb = {};
const equal = {};
for (const [k, [sql, shape]] of Object.entries(Q)) {
  const times = [];
  let answer;
  for (let i = 0; i < 8; i++) {
    const t = process.hrtime.bigint();
    answer = shape(await rows(sql));
    times.push(ms(t));
  }
  duckdb[k] = { cold_ms: times[0], warm_ms: times.slice(1), sql };
  try {
    assert.deepStrictEqual(answer, result.answers[k]);
    equal[k] = true;
  } catch (e) {
    equal[k] = false;
    duckdb[k].mismatch = e.message.slice(0, 600);
  }
  const med = a => [...a].sort((x, y) => x - y)[a.length >> 1];
  const tv = result.tantivy[k];
  console.log(`${k}: equal=${equal[k]} duckdb cold=${times[0].toFixed(2)} warm_med=${med(times.slice(1)).toFixed(2)} ms | tantivy cold=${tv.cold_ms?.toFixed(2)} warm_med=${tv.warm_ms ? med(tv.warm_ms).toFixed(2) : 'n/a'} ms`);
}
result.duckdb = {
  version: (await rows('select version()'))[0][0], threads, load_seconds: loadSeconds,
  settings: `in-memory DuckDB, one row per span, 7 columns read from the ndjson file (load time not in query times), ${threads} threads (default); results read into the client. cold_ms = first run after load. (d) uses a whole-word regexp on input and output; d_filter_only is that filter with count(*) only.`,
  queries: duckdb,
};
result.equal = equal;
result.ok = Object.values(equal).every(Boolean);
fs.writeFileSync(resultFile, JSON.stringify(result, null, 2));
console.log(`all answers equal: ${result.ok}; wrote ${resultFile}`);
process.exit(result.ok ? 0 : 1);
