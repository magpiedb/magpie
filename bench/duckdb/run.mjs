// Raw DuckDB: one row per span, no Mastra code. Shows what DuckDB itself can do.
// usage: node bench/duckdb/run.mjs ingest|query <profile> <variant>
//   variant = <text>[-art][-full]
//   text:  scan       = word match with a regex over every row (no index)
//          mastratext = the exact text expression Mastra's DuckDB store uses (trace-query.ts:203)
//          fts        = DuckDB's FTS extension (BM25 inverted index)
//   -art:  an ART index on traceId, built after the load, for the Q4 trace lookup. DuckDB 2.0 docs: "single-column ART
//          indexes improve the performance of highly selective queries using the indexed column"; "define an ART index
//          after bulk loading" (https://duckdb.org/docs/2.0/guides/performance/indexing). Costs load time and disk: both kept.
//   -full: fsync_mode=FULL: F_FULLFSYNC on macOS instead of fsync() (default STANDARD). https://duckdb.org/docs/2.0/configuration/overview
//          and src/common/local_file_system.cpp LocalFileSystem::FileSync at v2.0.1.
import { DuckDBInstance } from '@duckdb/node-api';
import fs from 'node:fs';
import path from 'node:path';
import { resultFile, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, exitOnWrong, checkSettings, peakRssBytes, runtimeFields } from '../fair.mjs';
import { snapshot, diskFields, variantPaths, restPlan, RULES } from '../fair-disk.mjs';

const [mode, profile = 'dev', variant = 'scan'] = process.argv.slice(2);
const vm = /^(scan|mastratext|fts)(-art)?(-full)?$/.exec(variant);
if (!vm) throw new Error(`unknown variant ${variant}: <scan|mastratext|fts>[-art][-full]`);
const [, text, art, full] = vm;
const fsyncMode = full ? 'FULL' : 'STANDARD';
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// Every variant has its own folder (bench/fair-disk.mjs): spans.duckdb, its .wal and its spill folder spans.duckdb.tmp
// (DuckDB's default temp_directory is <db>.tmp next to the file); the state file is next to the folder, outside it.
const { store, state: stateFile } = variantPaths(import.meta.dirname);
const dbFile = path.join(store, 'spans.duckdb');
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;

const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

// FTS options (https://duckdb.org/docs/2.0/core_extensions/full_text_search, extension of DuckDB v2.0.1). A word = a run of
// letters and digits, like the store's word rule (bench/real/convert.mjs, crates/core/src/tokenizer.rs): ignore = every
// run of other characters (default '(\\.|[^a-z])+' splits at every non a-z letter, so 'zqrarewordé' would hold the word).
// No stemming, no stop words, accents kept (strip_accents=0), lowercase (lower=1, as the store).
// The index tokenizes with string_split_regex(lower(s), '(<ignore>)|\s+') (its macro fts_main_spans.tokenize).
const FTS_OPTIONS = `stemmer='none', stopwords='none', ignore='[^\\p{L}\\p{N}]+', strip_accents=0, lower=1`;

if (mode === 'ingest') {
  // The store is new: run.sh made it in a fresh run root (bench/lane.sh); nothing here deletes a folder.
  const db = await DuckDBInstance.create(dbFile, { fsync_mode: fsyncMode });
  const c = await db.connect();
  // INSTALL can download the extension: before the timer (bench/FAIR-RUN.md, preparation is not ingest); LOAD is timed.
  if (text === 'fts') await c.run('install fts');
  const t0 = process.hrtime.bigint();
  await c.run(`create table spans as select * from read_json('${path.join(dataDir, 'spans.ndjson')}', format='newline_delimited',
    maximum_object_size=16777216,
    columns={traceId:'VARCHAR', userId:'VARCHAR', spanId:'VARCHAR', parentSpanId:'VARCHAR', name:'VARCHAR', spanType:'VARCHAR',
      model:'VARCHAR', startedAt:'BIGINT', endedAt:'BIGINT', inputTokens:'BIGINT', outputTokens:'BIGINT', error:'VARCHAR',
      input:'VARCHAR', output:'VARCHAR'})`);
  if (art) await c.run('create index spans_trace on spans(traceId)');
  if (text === 'fts') {
    await c.run('load fts');
    await c.run(`pragma create_fts_index('spans', 'spanId', 'input', 'output', ${FTS_OPTIONS})`);
  }
  await c.run('checkpoint');
  const seconds = ms(t0) / 1000;
  // Blocks in use after the checkpoint (table, ART, FTS tables): a diagnostic, NOT a file length (free blocks are in the file).
  const [size] = (await c.runAndReadAll('pragma database_size')).getRowObjectsJson();
  // A WAL left after the CHECKPOINT would hold state that is not in the file: the load is not done.
  if (fs.existsSync(`${dbFile}.wal`) && fs.statSync(`${dbFile}.wal`).size > 0) throw new Error('spans.duckdb.wal is not empty after CHECKPOINT');
  c.closeSync();
  db.closeSync();
  const disk = [dbFile, `${dbFile}.wal`].reduce((n, f) => n + (fs.existsSync(f) ? fs.statSync(f).size : 0), 0); // legacy disk_bytes, as before (after close)
  // The disk is measured at rest, by `rest` once this process has exited (bench/fair-disk.mjs).
  const rest = restPlan({ roots: [store], rules: RULES.duckdb, published: { named_files: [dbFile],
    method: 'st_size of spans.duckdb after CHECKPOINT (empty or no WAL) and close: the whole file, free blocks and the catalog included',
    cross_check: { used_block_bytes: Number(size.used_blocks) * Number(size.block_size), free_blocks: Number(size.free_blocks), block_size: Number(size.block_size) } } });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, rest, load_pid: process.pid, ingest_peak_rss_bytes: peakRssBytes() }));
  console.log(JSON.stringify({ variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  process.exit(0);
}

const db = await DuckDBInstance.create(dbFile, { access_mode: 'READ_ONLY' });
const c = await db.connect();
if (text === 'fts') await c.run('load fts');
const rows = async (sql, params = []) => (await c.runAndReadAll(sql, params)).getRowObjectsJson();

// A word W matches when W stands between characters that are not letters or digits. Three ways to say it:
const NW = '[^\\p{L}\\p{N}]'; // not a word character (letters, digits), as the FTS ignore option above
const word = {
  // A phrase "a b c" = the words in order with only non-word characters between them, in one field.
  scan: (col, w) => `regexp_matches(${col}, '(^|${NW})${w.split(' ').join(`${NW}+`)}(${NW}|$)')`,
  mastratext: (col, w) =>
    `contains(' ' || replace(lower(regexp_replace(nfc_normalize(${col}), '[^\\p{L}\\p{M}\\p{N}]+', ' ', 'g')), 'ς', 'σ') || ' ', ' ${w} ')`,
}[text];
const has = w => `(${word('input', w)} or ${word('output', w)})`;
// FTS gives a set of candidate spanIds (bag of words, no positions: the 2.0 FTS docs have no phrase operator). Phrase
// order and adjacency are then checked on the candidates only, per field, on the tokens of the index's own tokenizer:
// the field's words joined by one space must contain ' a b c '. The check runs inside the timed SQL.
const ftsIds = q => `(select spanId from (select spanId, fts_main_spans.match_bm25(spanId, '${q}', conjunctive := 1) s from spans) where s is not null)`;
const words = s => `(' ' || array_to_string(list_filter(fts_main_spans.tokenize(${s}), lambda x: x <> ''), ' ') || ' ')`;
const where = w => (text === 'fts' ? `spanId in ${ftsIds(w)}` : has(w));
const phrase =
  text === 'fts'
    ? `spanId in ${ftsIds(PHRASE)} and (contains(${words('input')}, ${words(`'${PHRASE}'`)}) or contains(${words('output')}, ${words(`'${PHRASE}'`)}))`
    : has(PHRASE);

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: async () => {
    const [r] = await rows(`select count(*) n from spans where ${where(RARE)}`);
    const n = Number(r.n);
    return () => [n === truth.q1_rare_spans, `count=${n}`];
  },
  Q2: async () => {
    const ids = (await rows(`select spanId from spans where ${where(COMMON)} order by startedAt desc, spanId limit 50`)).map(x => x.spanId);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: async () => {
    const [r] = await rows(`select count(*) n from spans where ${phrase}`);
    const n = Number(r.n);
    return () => [n === truth.q3_phrase_spans, `count=${n}`];
  },
  Q4: async () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = await rows('select * from spans where traceId = ?', [t.traceId]);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push(r);
    }
    times.sort((a, b) => a - b);
    // Checked after the timed part: all 14 fields of every span (bench/fair.mjs; BIGINT comes back as a string, it maps it).
    return { ms: times[times.length >> 1], check: () => {
      const bad = truth.q4_traces.map((t, i) => checkQ4Trace(got[i], t)).find(([ok]) => !ok);
      return [!bad, bad ? bad[1] : `payload_chars=${bytes}`];
    } };
  },
  Q5: async () => {
    const ids = (await rows(`select traceId from spans where spanType = 'agent_run' and userId = ? order by startedAt desc, traceId limit 50`, [Q5_USER])).map(x => x.traceId);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: async () => {
    const r = await rows(`select model, sum(inputTokens + outputTokens)::bigint n from spans where spanType = 'model_generation' and startedAt >= ${AGG_FROM} group by 1`);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return () => [sameSums(got, r.length, truth.q6_tokens_by_model), `groups=${r.length}`];
  },
  Q7: async () => {
    const match = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = '${Q7_MODEL}')`;
    const [n] = await rows(`select count(*) n ${match}`);
    const count = Number(n.n);
    const ids = (await rows(`select r.traceId ${match} order by r.startedAt desc, r.traceId limit 50`)).map(x => x.traceId);
    return () => [count === truth.q7_traces && same(ids, truth.q7_newest50), `count=${count}`];
  },
  Q8: async () => {
    const [r] = await rows(`select count(*) n from spans where ${where(COMMON)} and spanType = 'tool_call' and startedAt >= ${AGG_FROM}`);
    const n = Number(r.n);
    return () => [n === truth.q8_spans, `count=${n}`];
  },
};

// No answer cache exists in DuckDB 2.0; read back what this connection runs with (memory and threads are host-relative
// defaults: recorded, not capped) and that no external-file cache applies (no external files are read here).
const cfg = Object.fromEntries((await rows(`select name, value from duckdb_settings() where name in ('memory_limit', 'threads', 'enable_external_file_cache', 'access_mode', 'temp_directory')`)).map(r => [r.name, r.value]));
cfg.temp_directory = path.relative(root, cfg.temp_directory); // inside the store folder; no home path in a result file
const caches_checked = { note: 'DuckDB 2.0 has no answer or intermediate-result cache (enable_external_file_cache is for external files; none is read here); settings of the query connection read back', ...checkSettings({ access_mode: 'read_only' }, cfg, 'duckdb query connection'), ...cfg };
const queries = await runQueries(Q);
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const [{ v, src }] = await rows('select version() v, (select source_id from pragma_version()) src');
const [ext] = await rows(`select extension_version from duckdb_extensions() where extension_name = 'fts' and loaded`);
const nodeApi = JSON.parse(fs.readFileSync(path.join(root, 'node_modules/@duckdb/node-api/package.json'), 'utf8')).version;
const settings = [
  {
    scan: `word = regexp_matches per field, word boundary = a character that is not a letter or digit (${NW}); phrase = the words with only such characters between them; no text index`,
    mastratext: "word = Mastra's DuckDB store text expression (nfc_normalize, non letter/mark/digit runs to one space, lower, contains ' w '); no text index",
    fts: `FTS extension, create_fts_index(${FTS_OPTIONS}) (https://duckdb.org/docs/2.0/core_extensions/full_text_search); word = match_bm25(conjunctive := 1) not null; phrase = FTS candidates, then per field the index's own tokens (fts_main_spans.tokenize) joined by one space must contain ' a b c ', inside the timed query`,
  }[text],
  art ? 'ART index on traceId after the load (https://duckdb.org/docs/2.0/guides/performance/indexing: selective equality lookups)' : 'no ART index',
  `fsync_mode=${fsyncMode} (https://duckdb.org/docs/2.0/configuration/overview)`,
  'load: create table as select from read_json (one transaction), then indexes, then CHECKPOINT; INSTALL fts before the timer, LOAD fts timed; other settings default (threads = cores, memory_limit = 80% of RAM: the values in caches_checked)',
  'query process: READ_ONLY open; cold_ms = first run in a new process, OS file cache may be warm',
].join('; ');
fs.writeFileSync(resultFile(`duckdb-${variant}-${profile}.json`), JSON.stringify({
  engine: 'duckdb', variant, profile, version: `DuckDB ${v} (source ${src})${ext ? `, fts extension ${ext.extension_version}` : ''}, @duckdb/node-api ${nodeApi}`,
  settings,
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes,
  ...fairFields({
    durability: 'disk-synced',
    durability_note: `fsync_mode=${fsyncMode}: each commit syncs the WAL (WriteAheadLog::Flush -> Sync) and CHECKPOINT syncs the database file; ` +
      (process.platform === 'darwin'
        ? (full ? 'FULL uses fcntl(F_FULLFSYNC) on macOS (falls back to fsync if the file system refuses it).' : 'STANDARD uses fsync()/fdatasync(): on macOS that does not flush the drive cache (FULL does).')
        : (full ? 'FULL is the same call as STANDARD on Linux: fsync() (F_FULLFSYNC exists only on macOS).' : 'STANDARD uses fsync()/fdatasync() (Linux: the strongest sync call there).')) +
      ' The load is acknowledged after its final CHECKPOINT. https://duckdb.org/docs/2.0/configuration/overview; src/common/local_file_system.cpp and src/storage/write_ahead_log.cpp at v2.0.1.',
    caches_off: 'DuckDB 2.0 has no answer or intermediate-result cache (none in https://duckdb.org/docs/2.0/configuration/overview; the external file, Parquet metadata and HTTP caches are for external files, not used here). Buffer pool stays on.',
    caches_checked,
    disk: diskFields([ing.snap, snapshot({ phase: 'after-queries', roots: [store], rules: RULES.duckdb, published: { bytes: null, reason: 'not measured after the queries (READ_ONLY open; the file does not change)' } })],
      { bytes: ing.disk, note: 'lengths of the .duckdb and .wal files after close' }),
  }),
  ...runtimeFields({ ingest_peak_rss_bytes: ing.ingest_peak_rss_bytes }),
  queries,
}, null, 1));
exitOnWrong(queries);
