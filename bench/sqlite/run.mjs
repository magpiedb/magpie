// SQLite + FTS5 (node:sqlite, built into Node 24). One spans table, external-content FTS5 over input and output.
// usage: node bench/sqlite/run.mjs ingest|query <profile> [variant=fts5-os]
//   variants: fts5-os, fts5-disk, fts5c0-os, fts5c0-disk
//     fts5 / fts5c0: full-detail FTS5 (positions) / the same with columnsize=0 (no per-row token counts: smaller)
//     os / disk:     durability at commit: WAL + synchronous=NORMAL (OS-buffered) / WAL + synchronous=FULL + fullfsync
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';
import { resultFile, runQueries, sameSums, checkQ4Trace, useQ4Ref, fairFields, exitOnWrong, checkSettings, peakRssBytes, runtimeFields } from '../fair.mjs';
import { snapshot, diskFields, variantPaths, RULES } from '../fair-disk.mjs';

const [mode, profile = 'dev', variant = 'fts5-os'] = process.argv.slice(2);
const vm = /^(fts5|fts5c0)-(os|disk)$/.exec(variant);
if (!vm) throw new Error(`unknown variant ${variant} (fts5-os, fts5-disk, fts5c0-os, fts5c0-disk)`);
const [, index, tier] = vm;
const root = path.resolve(import.meta.dirname, '../..');
const dataDir = path.join(root, 'data', profile);
// Every variant has its own folder (bench/fair-disk.mjs): the store is spans.db and its -wal/-shm; the state file is next
// to the folder, outside it.
const { store, state: stateFile } = variantPaths(import.meta.dirname, profile, variant);
const dbFile = path.join(store, 'spans.db');
const truth = JSON.parse(fs.readFileSync(path.join(dataDir, 'truth.json'), 'utf8'));
useQ4Ref(dataDir); // the reference of the Q4 value check (bench/q4-ref.mjs)
const { RARE, COMMON, PHRASE } = truth.needles;
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const files = [dbFile, `${dbFile}-wal`, `${dbFile}-shm`];
const ms = t0 => Number(process.hrtime.bigint() - t0) / 1e6;

// Page cache and temp store: per connection (https://sqlite.org/pragma.html#pragma_cache_size: "the change only endures
// for the current session"), so the query process sets the same budget as the load.
const CACHE_PRAGMAS = ['cache_size = -262144', 'temp_store = MEMORY'];
// Durability (https://sqlite.org/pragma.html#pragma_synchronous; the SQLite is the one the running Node bundles: the result
// file records sqlite_version(), Node's version and the compile options):
//   os:   WAL + NORMAL: a commit is written to the WAL with no sync; "WAL mode does lose durability" across a power loss.
//         The WAL is synced before each checkpoint and the database after it.
//   disk: WAL + FULL: "an additional sync operation of the WAL file happens after each transaction commit"; fullfsync and
//         checkpoint_fullfsync make those syncs F_FULLFSYNC on macOS (https://sqlite.org/pragma.html#pragma_fullfsync,
//         #pragma_checkpoint_fullfsync; "Only Mac OS X supports F_FULLFSYNC"), as Magpie's Durability::Disk on macOS.
const DURABILITY_PRAGMAS = tier === 'os' ? ['synchronous = NORMAL'] : ['synchronous = FULL', 'fullfsync = 1', 'checkpoint_fullfsync = 1'];
const LOAD_PRAGMAS = ['journal_mode = WAL', ...DURABILITY_PRAGMAS, ...CACHE_PRAGMAS];
// unicode61 with remove_diacritics 0: words are not changed (default 1 folds Latin accents); separators = Unicode space and
// punctuation, token chars = L* N* Co (https://sqlite.org/fts5.html#unicode61_tokenizer). No Porter stemming.
// columnsize=0 drops the %_docsize table (token counts per row); only xColumnSize (bm25 and ranking functions) needs it and
// it still works, more slowly (https://sqlite.org/fts5.html#the_columnsize_option). No query here ranks.
// detail stays full (default): phrase queries need positions (https://sqlite.org/fts5.html#the_detail_option).
const FTS_OPTIONS = `content='spans', content_rowid='id', tokenize='unicode61 remove_diacritics 0'${index === 'fts5c0' ? ', columnsize=0' : ''}`;
const SETTINGS = `node:sqlite (bundled SQLite). Load pragmas: ${LOAD_PRAGMAS.join(', ')} (${tier === 'os' ? 'WAL + NORMAL: OS-buffered at commit, synced at checkpoint' : 'WAL + FULL + fullfsync: F_FULLFSYNC of the WAL at each commit'}, https://sqlite.org/pragma.html#pragma_synchronous; 256 MB page cache; temp b-trees in RAM). ` +
  'Rows inserted in transactions of 5000 with one prepared statement; secondary indexes and FTS built after the load (FTS rebuild + optimize), then pragma optimize (recommended after CREATE INDEX, https://sqlite.org/pragma.html#pragma_optimize) and wal_checkpoint(TRUNCATE). ' +
  `FTS5 ${FTS_OPTIONS}, detail=full (https://sqlite.org/fts5.html: remove_diacritics 0 keeps words unchanged${index === 'fts5c0' ? '; columnsize=0 drops per-row token counts, used only by ranking' : ''}). ` +
  `Indexes: spans(traceId), spans(userId, startedAt), spans(spanType, startedAt). Query process: read-only open, pragmas ${CACHE_PRAGMAS.join(', ')} (per connection); cold_ms = first run in a new process, OS file cache may be warm. ` +
  'Word = FTS5 MATCH on the quoted token; phrase = FTS5 phrase "a b c" (must be adjacent, in order, inside one column). No answer cache exists in SQLite to turn off.';

if (mode === 'ingest') {
  // run.sh acquired the store empty (bench/fair-store.mjs): nothing to delete here.
  const t0 = process.hrtime.bigint();
  const db = new DatabaseSync(dbFile);
  for (const p of LOAD_PRAGMAS) db.exec(`pragma ${p}`);
  db.exec(`create table spans (id integer primary key, traceId text, userId text, spanId text, parentSpanId text, name text,
    spanType text, model text, startedAt integer, endedAt integer, inputTokens integer, outputTokens integer, error text,
    input text, output text)`);
  const cols = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
    'inputTokens', 'outputTokens', 'error', 'input', 'output'];
  const ins = db.prepare(`insert into spans (${cols}) values (${cols.map(() => '?')})`);
  // Stream line by line: heavy is 4.8 GB, never held in memory.
  const rl = readline.createInterface({ input: fs.createReadStream(path.join(dataDir, 'spans.ndjson'), { highWaterMark: 8 << 20 }), crlfDelay: Infinity });
  let n = 0;
  db.exec('begin');
  for await (const line of rl) {
    if (!line) continue;
    const o = JSON.parse(line);
    ins.run(...cols.map(c => o[c]));
    if (++n % 5000 === 0) { db.exec('commit'); db.exec('begin'); }
  }
  db.exec('commit');
  db.exec('create index spans_trace on spans(traceId)');
  db.exec('create index spans_user_started on spans(userId, startedAt)');
  db.exec('create index spans_type_started on spans(spanType, startedAt)');
  db.exec(`create virtual table spans_fts using fts5(input, output, ${FTS_OPTIONS})`);
  db.exec(`insert into spans_fts(spans_fts) values('rebuild')`);
  db.exec(`insert into spans_fts(spans_fts) values('optimize')`);
  db.exec('pragma optimize');
  // The checkpoint must have moved the whole WAL into the db file: busy = 0 and every frame checkpointed.
  const cp = db.prepare('pragma wal_checkpoint(TRUNCATE)').get();
  const seconds = ms(t0) / 1000;
  if (cp.busy !== 0 || cp.log !== cp.checkpointed) throw new Error(`wal_checkpoint(TRUNCATE) did not finish: ${JSON.stringify(cp)}`);
  // Used pages (tables, B-tree indexes, FTS shadow tables): a diagnostic, NOT a file length (free pages are in the file).
  const page = db.prepare('pragma page_size').get().page_size;
  const used = db.prepare('pragma page_count').get().page_count - db.prepare('pragma freelist_count').get().freelist_count;
  if (n !== truth.spans) throw new Error(`loaded ${n} spans, truth says ${truth.spans}`);
  // The disk inventory (bench/fair-disk.mjs). The headline, as for every engine: after the load with the engine OPEN
  // (this connection; its -wal and -shm files are there). L = the whole db file after the TRUNCATE checkpoint: tables,
  // indexes, FTS shadow tables, the catalog and free pages (they are in the file).
  const pub = () => ({ bytes: fs.statSync(dbFile).size, exact: true, files: 1,
    method: 'st_size of spans.db after pragma wal_checkpoint(TRUNCATE) (busy 0, every WAL frame checkpointed): the whole file, free pages included',
    cross_check: { used_page_bytes: used * page, page_size: page } });
  const snap = snapshot({ phase: 'after-load', roots: [store], rules: RULES.sqlite, published: pub() });
  db.close();
  const disk = files.reduce((s, f) => s + (fs.existsSync(f) ? fs.statSync(f).size : 0), 0); // legacy disk_bytes, as before (after close)
  // After the close of the last connection (SQLite deletes the -wal and -shm files then): an extra observation.
  const closed = snapshot({ phase: 'after-load-closed', roots: [store], rules: RULES.sqlite, published: pub() });
  fs.writeFileSync(stateFile, JSON.stringify({ seconds, disk, snap, closed, ingest_peak_rss_bytes: peakRssBytes() }));
  console.log(JSON.stringify({ engine: 'sqlite', variant, profile, ingest_seconds: +seconds.toFixed(2), disk_GB: +(disk / 1e9).toFixed(3) }));
  process.exit(0);
}

const db = new DatabaseSync(dbFile, { readOnly: true });
for (const p of CACHE_PRAGMAS) db.exec(`pragma ${p}`);
const stmts = new Map();
const rows = (sql, params = []) => {
  if (!stmts.has(sql)) stmts.set(sql, db.prepare(sql));
  return stmts.get(sql).all(...params);
};
// FTS5 string: a double-quoted string is one phrase; a single word in quotes is a whole-token match.
const fts = w => `"${w}"`;
const match = 'id in (select rowid from spans_fts where spans_fts match ?)';

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
// Each query builds its answer inside the timed part and returns its check (bench/fair.mjs runQueries).
const Q = {
  Q1: () => {
    const [r] = rows('select count(*) n from spans_fts where spans_fts match ?', [fts(RARE)]);
    return () => [r.n === truth.q1_rare_spans, `count=${r.n}`];
  },
  Q2: () => {
    const ids = rows(`select spanId from spans where ${match} order by startedAt desc, spanId limit 50`, [fts(COMMON)]).map(x => x.spanId);
    return () => [same(ids, truth.q2_newest50), `rows=${ids.length}`];
  },
  Q3: () => {
    const [r] = rows('select count(*) n from spans_fts where spans_fts match ?', [fts(PHRASE)]);
    return () => [r.n === truth.q3_phrase_spans, `count=${r.n}`];
  },
  Q4: () => {
    const times = [], got = [];
    let bytes = 0;
    for (const t of truth.q4_traces) {
      const t0 = process.hrtime.bigint();
      const r = rows('select * from spans where traceId = ?', [t.traceId]);
      for (const x of r) bytes += x.input.length + x.output.length;
      times.push(ms(t0));
      got.push(r);
    }
    times.sort((a, b) => a - b);
    // Checked after the timed part: all 14 fields of every span (bench/fair.mjs).
    return { ms: times[times.length >> 1], check: () => {
      const bad = truth.q4_traces.map((t, i) => checkQ4Trace(got[i], t)).find(([ok]) => !ok);
      return [!bad, bad ? bad[1] : `payload_chars=${bytes}`];
    } };
  },
  Q5: () => {
    const ids = rows(`select traceId from spans where spanType = 'agent_run' and userId = ? order by startedAt desc, traceId limit 50`, [Q5_USER]).map(x => x.traceId);
    return () => [same(ids, truth.q5_newest50), `rows=${ids.length}`];
  },
  Q6: () => {
    const r = rows(`select model, sum(inputTokens + outputTokens) n from spans where spanType = 'model_generation' and startedAt >= ? group by 1`, [AGG_FROM]);
    const got = Object.fromEntries(r.map(x => [x.model, Number(x.n)]));
    return () => [sameSums(got, r.length, truth.q6_tokens_by_model), `groups=${r.length}`];
  },
  Q7: () => {
    const m = `from spans r where r.spanType = 'agent_run'
      and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
      and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = ?)`;
    const [n] = rows(`select count(*) n ${m}`, [Q7_MODEL]);
    const ids = rows(`select r.traceId ${m} order by r.startedAt desc, r.traceId limit 50`, [Q7_MODEL]).map(x => x.traceId);
    return () => [n.n === truth.q7_traces && same(ids, truth.q7_newest50), `count=${n.n}`];
  },
  Q8: () => {
    const [r] = rows(`select count(*) n from spans where ${match} and spanType = 'tool_call' and startedAt >= ?`, [fts(COMMON), AGG_FROM]);
    return () => [r.n === truth.q8_spans, `count=${r.n}`];
  },
};

// No answer cache exists in SQLite: what is read back is the page cache budget of this connection (a data cache, kept).
const pragmas = Object.fromEntries(['cache_size', 'mmap_size', 'journal_mode', 'synchronous', 'temp_store'].map(p => [p, Object.values(rows(`pragma ${p}`)[0])[0]]));
const caches_checked = { note: 'SQLite and FTS5 have no answer or intermediate-result cache; the page cache of the query connection is read back', ...checkSettings({ cache_size: -262144 }, pragmas, 'sqlite query connection'), ...pragmas };
const queries = await runQueries(Q);
const ing = JSON.parse(fs.readFileSync(stateFile, 'utf8'));
const after = snapshot({ phase: 'after-queries', roots: [store], rules: RULES.sqlite, published: { bytes: null, reason: 'not measured after the queries (read-only connection; the db file does not change)' } });
const [{ v }] = rows('select sqlite_version() v');
const compileOptions = rows('pragma compile_options').map(x => x.compile_options);
fs.writeFileSync(resultFile(`sqlite-${variant}-${profile}.json`), JSON.stringify({
  engine: 'sqlite', variant, profile, version: `SQLite ${v} (node:sqlite, Node ${process.versions.node})`, settings: SETTINGS,
  compile_options: compileOptions,
  ingest_seconds: ing.seconds, ingest_spans_per_sec: Math.round(truth.spans / ing.seconds), raw_bytes: truth.bytes,
  ...fairFields({
    durability: tier === 'os' ? 'OS-buffered' : 'disk-synced',
    durability_note: tier === 'os'
      ? 'journal_mode=WAL, synchronous=NORMAL: a commit (every 5000 rows) is in the WAL with no sync; the WAL is synced before a checkpoint and the db after it, so the load is synced (fsync, not F_FULLFSYNC) at its final wal_checkpoint(TRUNCATE). https://sqlite.org/pragma.html#pragma_synchronous'
      : 'journal_mode=WAL, synchronous=FULL, fullfsync=1, checkpoint_fullfsync=1: the WAL is synced with F_FULLFSYNC (macOS) after each commit (every 5000 rows), and the checkpoint too. https://sqlite.org/pragma.html#pragma_synchronous #pragma_fullfsync #pragma_checkpoint_fullfsync',
    caches_off: 'SQLite and FTS5 have no answer or intermediate-result cache (none in https://sqlite.org/pragma.html or https://sqlite.org/fts5.html); prepared statements are reused (plans, not rows). Page cache stays on: cache_size=-262144 (256 MiB) in the query connection.',
    caches_checked,
    disk: diskFields([ing.snap, ing.closed, after], { bytes: ing.disk, note: 'lengths of the db, -wal and -shm files after the load process closed the db' }),
  }),
  ...runtimeFields({ ingest_peak_rss_bytes: ing.ingest_peak_rss_bytes }),
  queries,
}, null, 1));
exitOnWrong(queries);
