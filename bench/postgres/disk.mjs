// The disk inventory of a Postgres store (bench/fair-disk.mjs contract), shared by bench/postgres and bench/paradedb: one
// rule for both. run.sh mounts the store root (bench/<harness>/.data/<profile>-<variant>) at /var/lib/postgresql; PGDATA
// is read from the server (postgres:18 = /var/lib/postgresql/18/docker), never assumed, so another major works too.
import fs from 'node:fs';
import path from 'node:path';
import { snapshot, restPlan } from '../fair-disk.mjs';

const MOUNT = '/var/lib/postgresql';

// W by kind (paths relative to the store root, PGDATA at any depth below it). base/ = the relations of every database
// (tables, TOAST, indexes, each database's catalog); global/ = the shared catalogs and pg_control.
// https://www.postgresql.org/docs/18/storage-file-layout.html
export const RULES = [
  [/(^|\/)pg_wal\//, 'wal'],
  [/(^|\/)pgsql_tmp/, 'temp'],
  [/(^|\/)(log|pg_log)\//, 'logs'],
  [/(^|\/)base\//, 'data'],
  [/(^|\/)(global|pg_xact|pg_multixact|pg_commit_ts|pg_subtrans|pg_twophase|pg_serial|pg_snapshots|pg_notify|pg_logical|pg_replslot|pg_stat|pg_stat_tmp|pg_dynshmem|pg_tblspc)\//, 'metadata'],
  [/(^|\/)(PG_VERSION|[^/]+\.conf|postmaster\.(opts|pid)|current_logfiles)$/, 'metadata'],
];

// The rest plan of the store (bench/fair-disk.mjs `rest` measures it with the server stopped). L is read now, from the
// running server, after the load's CHECKPOINT: pg_total_relation_size('spans'): the server stats every segment file of every fork of
// the table, its TOAST table and every index (calculate_relation_size, src/backend/utils/adt/dbsize.c at REL_18_7:
// https://github.com/postgres/postgres/blob/REL_18_7/src/backend/utils/adt/dbsize.c), so it is the file lengths of the
// relations the catalog names: exact. crossCheck: more parts of L, recorded, never added to it.
//   proxy: a reason why L is NOT exact for this engine (ParadeDB): then exact: false, with the reason in the method.
export const pgPlan = async (rows, { store, crossCheck = {}, proxy = null }) => {
  const [{ data_directory: d }] = await rows('show data_directory');
  if (d !== MOUNT && !d.startsWith(MOUNT + '/')) throw new Error(`data_directory ${d} is outside the bind mount ${MOUNT}: the store root would miss it`);
  if (!fs.existsSync(path.join(store, d.slice(MOUNT.length), 'PG_VERSION'))) throw new Error(`data_directory ${d}: no PG_VERSION at its place under the store root`);
  const [s] = await rows(`select pg_total_relation_size('spans')::bigint total, pg_table_size('spans')::bigint tbl, pg_indexes_size('spans')::bigint idx,
    current_setting('logging_collector') lc, current_setting('log_directory') ld`);
  return restPlan({
    roots: [store], rules: RULES, linkMap: [[MOUNT, store]],
    published: {
      bytes: Number(s.total), exact: !proxy,
      method: (proxy ? `PROXY (${proxy}): ` : '') + "pg_total_relation_size('spans'): the server stats each file of the table (every fork), its TOAST table and TOAST index and every index (dbsize.c calculate_relation_size at REL_18_7; https://www.postgresql.org/docs/18/functions-admin.html#FUNCTIONS-ADMIN-DBSIZE)",
      cross_check: { pg_table_size: Number(s.tbl), pg_indexes_size: Number(s.idx), ...crossCheck, note: 'parts of L for a check (table + indexes = L), never added to it' },
    },
    boundary: `the root is the bind mount of ${MOUNT} (PGDATA ${d} below it). Server log: logging_collector=${s.lc}` +
      (s.lc === 'on' ? ` (log_directory=${s.ld}; inside the root only when relative to PGDATA)` : ' (the log goes to stderr = docker logs, outside the root)') +
      '. Outside the root and holding no data at rest: the socket folder /var/run/postgresql and /dev/shm (--shm-size).',
  });
};

// ParadeDB (review M2): that pg_search 0.27.1 keeps all of its bm25 index in the files of its PostgreSQL relation is not
// checked against the pinned layout (OPEN). Until it is, L is a proxy: exact: false. W and A of the whole PGDATA count
// every file anyway; the bm25 relation size is a cross-check, never added again.
export const PARADEDB_PROXY = 'pg_search 0.27.1: that the whole bm25 index is in its relation files is not verified';
export const paradedbPlan = async (rows, { store }) => {
  const [{ b }] = await rows(`select pg_relation_size('spans_bm25')::bigint b`);
  return pgPlan(rows, { store, crossCheck: { bm25_index_pg_relation_size: Number(b) }, proxy: PARADEDB_PROXY });
};

// After the queries (an extra observation, server running): W and A only.
export const pgAfterQueries = store => snapshot({ phase: 'after-queries', roots: [store], rules: RULES, linkMap: [[MOUNT, store]],
  published: { bytes: null, reason: 'not measured after the queries' } });
