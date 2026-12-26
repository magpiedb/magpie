// The models of the traces of a table. A browser sends at most 6 requests at once to one server (HTTP/1.1), so one
// request per row makes a long table wait. The rows that ask in the same tick share their requests: one sum of their
// spans by model, then one sum by trace for each model. Each row gets the rows that its own request gives, in the same
// order, without the row of the spans with no model.

import type { QueryClient } from '@tanstack/react-query';
import { api, ApiError } from './api';
import type { GroupRow } from './types';

export interface ModelRows {
  rows: GroupRow[];
}

/** Fewer rows than this ask one by one: a new trace of the live list stays one request. */
const FEW = 8;
/**
 * The most trace ids in one request: all the rows of a session. With 100 the 500 rows of a session were not faster than
 * one request per row on a near server: each round of requests waits for a page that draws 500 rows.
 */
const CHUNK = 500;
/** The most models that a batch asks for: each request of a model sends all its ids again. */
const MOST_MODELS = 25;
/** The most requests of batches at once: the browser keeps 2 of its 6 connections for the rest of the page. */
const AT_ONCE = 4;

interface Ask {
  traceId: string;
  signal: AbortSignal;
  resolve: (r: ModelRows | Promise<ModelRows>) => void;
  reject: (e: unknown) => void;
}

const one = (traceId: string, signal: AbortSignal) => api<ModelRows>('/v1/aggregate', { filter: { traceId }, groupBy: { field: 'model' } }, signal);

let waiting: Ask[] = [];

/** The query function of `['models', traceId]`. */
export function modelsOf({ client, queryKey, signal }: { client: QueryClient; queryKey: readonly [string, string]; signal: AbortSignal }): Promise<ModelRows> {
  const traceId = queryKey[1];
  // The last try (`retry`, api.ts) is the row's own: what stops only the large request does not leave a table empty.
  if ((client.getQueryState(queryKey)?.fetchFailureCount ?? 0) >= 2) return one(traceId, signal);
  return new Promise((resolve, reject) => {
    if (!waiting.length) setTimeout(flush);
    waiting.push({ traceId, signal, resolve, reject });
  });
}

function flush(): void {
  // A row that left the page, or that an API key change stopped (`resetAnswers`), asks for nothing.
  const asks = waiting.filter((a) => !a.signal.aborted);
  waiting = [];
  for (let i = 0; i < asks.length; i += CHUNK) {
    const part = asks.slice(i, i + CHUNK);
    if (part.length < FEW) alone(part);
    else void batch(part);
  }
}

/** One request per row. */
function alone(asks: Ask[]): void {
  for (const a of asks) if (!a.signal.aborted) a.resolve(one(a.traceId, a.signal));
}

async function batch(asks: Ask[]): Promise<void> {
  // The requests stop when no row waits for them any more; one row that leaves stops nothing.
  const stop = new AbortController();
  const left = () => {
    if (asks.every((a) => a.signal.aborted)) stop.abort();
  };
  for (const a of asks) a.signal.addEventListener('abort', left);
  try {
    const found = await together([...new Set(asks.map((a) => a.traceId))], stop.signal);
    if (!found) alone(asks);
    else for (const a of asks) a.resolve({ rows: found.get(a.traceId) ?? [] });
  } catch (e) {
    stop.abort(); // the other requests of a failed batch are for nothing
    // An answer that a retry cannot change (a server that takes no list this long): the rows ask one by one. Not when
    // the key was refused, or when the server asks for fewer requests.
    if (e instanceof ApiError && e.status >= 400 && e.status < 500 && ![401, 403, 429].includes(e.status)) alone(asks);
    else for (const a of asks) a.reject(e);
  } finally {
    for (const a of asks) a.signal.removeEventListener('abort', left);
  }
}

/** The rows of each trace, by model in the order of the server; null when one request per trace is better. */
async function together(ids: string[], signal: AbortSignal): Promise<Map<string, GroupRow[]> | null> {
  const or = ids.map((traceId) => ({ traceId }));
  // With a model for every second row the batch was slower than the rows alone on a near server, and sent twice the
  // bytes (results/cost-2026-12-26/models-batch, where the numbers of this file are from).
  const most = Math.min(Math.floor(ids.length / 4), MOST_MODELS);
  // One row more than `most` and the row of no model: a list that `limit` cut is always too long to use.
  const all = await slot(signal, () => api<ModelRows>('/v1/aggregate', { filter: { or }, groupBy: { field: 'model' }, limit: most + 2 }, signal));
  const models = all.rows.filter((r) => typeof r.key === 'string');
  if (models.length > most) return null;
  const answers = await Promise.all(
    models.map((m) => slot(signal, () => api<ModelRows>('/v1/aggregate', { filter: { model: m.key as string, or }, groupBy: { field: 'traceId' } }, signal))),
  );
  const found = new Map<string, GroupRow[]>();
  for (const [i, m] of models.entries()) {
    let count = 0;
    for (const r of answers[i].rows) {
      count += r.count;
      const id = r.key as string;
      const rows = found.get(id);
      const row = { key: m.key, count: r.count, sums: [] };
      if (rows) rows.push(row);
      else found.set(id, [row]);
    }
    // The filter found fewer spans than the sum by model: a name too long for the index (65,530 bytes), or spans
    // deleted in between. More spans: a commit came in between, and the answers of the other models are older. Never a
    // list with a model missing.
    if (count !== m.count) return null;
  }
  return found;
}

let running = 0;
const queue: (() => void)[] = [];

/** Runs `f` when fewer than AT_ONCE run; not at all when `signal` stopped it before its turn. */
async function slot<T>(signal: AbortSignal, f: () => Promise<T>): Promise<T> {
  if (running >= AT_ONCE) await new Promise<void>((go) => queue.push(go));
  else running++;
  try {
    signal.throwIfAborted();
    return await f();
  } finally {
    const next = queue.shift();
    if (next) next(); // it takes this place
    else running--;
  }
}
