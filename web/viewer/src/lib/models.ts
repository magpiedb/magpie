// The models of the traces of a table. The rows that ask in the same tick share their requests (lib/share.ts): one sum
// of their spans by model, then one sum by trace for each model. Each row gets the rows that its own request gives, in
// the same order, without the row of the spans with no model.

import type { QueryClient } from '@tanstack/react-query';
import { api } from './api';
import { type Ask as Waiting, FEW, lastTry, live, share, slot } from './share';
import type { GroupRow } from './types';

export interface ModelRows {
  rows: GroupRow[];
}

/**
 * The most trace ids in one request: all the rows of a session. With 100 the 500 rows of a session were not faster than
 * one request per row on a near server: each round of requests waits for a page that draws 500 rows.
 */
const CHUNK = 500;
/** The most models that a batch asks for: each request of a model sends all its ids again. */
const MOST_MODELS = 25;

interface Ask extends Waiting<ModelRows> {
  traceId: string;
}

const one = (traceId: string, signal: AbortSignal) => api<ModelRows>('/v1/aggregate', { filter: { traceId }, groupBy: { field: 'model' } }, signal);

let waiting: Ask[] = [];

/** The query function of `['models', traceId]`. */
export function modelsOf({ client, queryKey, signal }: { client: QueryClient; queryKey: readonly [string, string]; signal: AbortSignal }): Promise<ModelRows> {
  const traceId = queryKey[1];
  if (lastTry(client, queryKey)) return one(traceId, signal);
  return new Promise((resolve, reject) => {
    if (!waiting.length) setTimeout(flush);
    waiting.push({ traceId, signal, resolve, reject });
  });
}

function flush(): void {
  const asks = live(waiting);
  waiting = [];
  for (let i = 0; i < asks.length; i += CHUNK) {
    const part = asks.slice(i, i + CHUNK);
    if (part.length < FEW) alone(part);
    else void batch(part);
  }
}

/** One request per row. */
function alone(asks: Ask[]): void {
  for (const a of live(asks)) a.resolve(one(a.traceId, a.signal));
}

const batch = (asks: Ask[]) =>
  share(asks, alone, async (signal) => {
    const found = await together([...new Set(asks.map((a) => a.traceId))], signal);
    if (!found) alone(asks);
    else for (const a of asks) a.resolve({ rows: found.get(a.traceId) ?? [] });
  });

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
