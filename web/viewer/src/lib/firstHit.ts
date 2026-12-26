// The first matching step of the traces of a list (D-ui-11). The rows that ask for the same search in the same tick
// share their searches (lib/share.ts): one search over many traces, oldest first, has the first hit of each of them.
// An agent that repeats its conversation matches again in every later step, so the hits of a few traces can fill the
// answer. A trace has at most as many hits as spans: a search takes traces until their spans reach its limit.

import type { QueryClient } from '@tanstack/react-query';
import { api } from './api';
import { parse, textFilter } from './search';
import { type Ask as Waiting, FEW, lastTry, live, share, slot } from './share';
import type { SpanList, SpanRef } from './types';

/** The most hits in the answer of one search. */
const LIMIT = 400;
/** A trace with more spans than this asks alone. */
const LONG = LIMIT / 2;
/** The most traces in one search. */
const MOST_TRACES = 50;

type Key = readonly [string, string, string];
interface Ask extends Waiting<SpanList> {
  traceId: string;
  spans: number;
}

const search = (q: string, of: object, limit: number, signal: AbortSignal) => api<SpanList>('/v1/search', { filter: { ...textFilter(q), ...of }, sort: 'oldest', limit }, signal);
const one = (q: string, traceId: string, signal: AbortSignal) => search(q, { traceId }, 1, signal);

/**
 * True when the page came over HTTP/2 or 3 (a proxy with TLS). The browser then sends the requests of all rows at once,
 * and for long loops the few large answers came 250 ms later than the many small ones (100 ms round trip;
 * results/cost-2026-12-26/first-hit): each row asks alone, but not for a `contains` (`walksWords`).
 */
function manyAtOnce(): boolean {
  const [page] = performance.getEntriesByType('navigation') as PerformanceNavigationTiming[];
  return /^h[23]/.test(page?.nextHopProtocol ?? '');
}

/**
 * True when the search has a `contains` (`*fund*`): each search then walks the whole word list, so the rows share over
 * HTTP/2 too. Loops with few different words get slower by it (results/cost-2026-12-26/h2-contains).
 */
const walksWords = (q: string) => parse(q).texts.some((t) => 'contains' in t);

/** The rows that wait, by the text of their search. */
const waiting = new Map<string, Ask[]>();

/** The query function of `['first-hit', traceId, q]`. `spans`: how many spans the list says the trace has. */
export function firstHitOf({ client, queryKey, signal }: { client: QueryClient; queryKey: Key; signal: AbortSignal }, spans: number): Promise<SpanList> {
  const [, traceId, q] = queryKey;
  if ((manyAtOnce() && !walksWords(q)) || lastTry(client, queryKey)) return one(q, traceId, signal);
  return new Promise((resolve, reject) => {
    const asks = waiting.get(q) ?? [];
    if (!asks.length) {
      waiting.set(q, asks);
      setTimeout(() => flush(q));
    }
    asks.push({ traceId, spans, signal, resolve, reject });
  });
}

function flush(q: string): void {
  const asks = live(waiting.get(q)!);
  waiting.delete(q);
  if (asks.length < FEW) return alone(q, asks);
  let part: Ask[] = [];
  let spans = 0;
  const send = () => {
    if (part.length > 1) void batch(q, part);
    else alone(q, part);
    part = [];
    spans = 0;
  };
  for (const a of asks) {
    if (a.spans > LONG) {
      alone(q, [a]);
      continue;
    }
    if (spans + a.spans > LIMIT || part.length === MOST_TRACES) send();
    part.push(a);
    spans += a.spans;
  }
  send();
}

/** One search per row. */
function alone(q: string, asks: Ask[]): void {
  for (const a of live(asks)) a.resolve(one(q, a.traceId, a.signal));
}

const batch = (q: string, asks: Ask[]) =>
  share(asks, (l) => alone(q, l), async (signal) => {
    const page = await slot(signal, () => search(q, { or: live(asks).map(({ traceId }) => ({ traceId })) }, LIMIT, signal));
    const first = new Map<string, SpanRef>();
    for (const s of page.spans) if (!first.has(s.traceId)) first.set(s.traceId, s);
    const cut: Ask[] = [];
    for (const a of asks) {
      const s = first.get(a.traceId);
      // The traces got more spans since the list was read, so the answer has a next page: its hit may be there.
      if (!s && page.nextCursor) cut.push(a);
      else a.resolve({ spans: s ? [s] : [] });
    }
    alone(q, cut);
  });
