// The wait of bench/quickwit/run.sh after each start of the Quickwit server, before anything is timed. Two steps:
//   1. every span searchable: a count of all spans (query *, max_hits 0) answers the truth's count. Quickwit v0.9.3
//      answers this from split metadata (quickwit-search/src/root.rs is_metadata_count_request_with_ast): no split is
//      opened, so the first timed query stays the cold one.
//   2. a searcher in the pool: the same count with a start_timestamp after all data (2100-01-01). Every split is pruned
//      by time, so again no split is opened; but it is not a metadata count, so the root search assigns jobs, and that
//      fails with "no available searcher nodes in the cluster" while the searcher pool is still empty
//      (search_job_placer.rs assign_jobs; review F2 of 926e036). Wait for HTTP 200 with num_hits 0.
// readyz alone is not enough: after the restart of the at-rest step, readyz said ready while every search failed for
// 0.8 s, and all 64 query runs of the dev step failed (2026-12-05).
// usage: node bench/quickwit/wait.mjs <base url> <want spans> [timeout s]   exit 0 = ready; 1 = not ready in time
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';

export const AFTER_ALL_DATA = 4102444800; // 2100-01-01T00:00:00Z, in seconds (the search API's start_timestamp)

const post = async (url, body) => {
  try {
    const r = await fetch(url, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
    const text = await r.text();
    let json = null;
    try { json = JSON.parse(text); } catch {}
    return { status: r.status, json };
  } catch { return { status: 0, json: null }; }
};

// Returns { ok, step, tries: { count, pool } } (step: the step that did not finish when ok is false).
export const waitReady = async (base, want, { timeoutMs = 120_000, pollMs = 200, sleep = ms => new Promise(r => setTimeout(r, ms)) } = {}) => {
  const url = `${base}/api/v1/spans/search`;
  const end = Date.now() + timeoutMs;
  const tries = { count: 0, pool: 0 };
  for (;;) { // 1. every span searchable
    tries.count++;
    const r = await post(url, { query: '*', max_hits: 0 });
    if (r.status === 200 && r.json?.num_hits === want) break;
    if (Date.now() >= end) return { ok: false, step: 'count', tries };
    await sleep(pollMs);
  }
  for (;;) { // 2. a searcher in the pool, no split opened
    tries.pool++;
    const r = await post(url, { query: '*', max_hits: 0, start_timestamp: AFTER_ALL_DATA });
    if (r.status === 200 && r.json?.num_hits === 0) return { ok: true, tries };
    if (Date.now() >= end) return { ok: false, step: 'pool', tries };
    await sleep(pollMs);
  }
};

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fs.realpathSync(fileURLToPath(import.meta.url))) {
  const [base, want, timeout] = process.argv.slice(2);
  if (!base || !(Number(want) >= 0)) { console.error('usage: node bench/quickwit/wait.mjs <base url> <want spans> [timeout s]'); process.exit(2); }
  const r = await waitReady(base, Number(want), { timeoutMs: Number(timeout ?? 120) * 1000 });
  if (!r.ok) { console.error(`quickwit not ready after ${timeout ?? 120} s: step ${r.step} (${JSON.stringify(r.tries)})`); process.exit(1); }
}
