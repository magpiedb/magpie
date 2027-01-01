// The first matching step of the traces of a list (D-ui-11). The rows that ask for the same search in the same tick
// share their searches (lib/share.ts): one search over many traces, oldest first, has the first hit of each of them.
// An agent that repeats its conversation matches again in every later step, so the hits of a few traces can fill the
// answer. A trace has at most as many hits as spans: a search takes traces until their spans reach its limit.

import type { QueryClient } from '@tanstack/react-query';
import { api } from './api';
import { parse, textFilter, type Side } from './search';
import { type Ask as Waiting, FEW, lastTry, live, share, slot } from './share';
import type { SpanFilter, SpanList, SpanRef } from './types';

/** The most hits in the answer of one search. */
const LIMIT = 400;
/** A trace with more spans than this asks alone. */
const LONG = LIMIT / 2;
/** The most traces in one search. */
const MOST_TRACES = 50;

type Key = readonly [name: string, traceId: string, q: string, side?: Side];
/** The words of the search, on the side that it asks for. */
type Words = SpanFilter | null;
interface Ask extends Waiting<SpanList> {
  traceId: string;
  spans: number;
}

const search = (words: Words, of: object, limit: number, signal: AbortSignal) => api<SpanList>('/v1/search', { filter: { ...words, ...of }, sort: 'oldest', limit }, signal);
const one = (words: Words, traceId: string, signal: AbortSignal) => search(words, { traceId }, 1, signal);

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

/** The rows that wait, by the words of their search and their side. */
const waiting = new Map<string, Ask[]>();

/** The query function of `['first-hit', traceId, q, side]`. `spans`: how many spans the list says the trace has. */
export function firstHitOf({ client, queryKey, signal }: { client: QueryClient; queryKey: Key; signal: AbortSignal }, spans: number): Promise<SpanList> {
  const [, traceId, q, side] = queryKey;
  const words = textFilter(q, side);
  if ((manyAtOnce() && !walksWords(q)) || lastTry(client, queryKey)) return one(words, traceId, signal);
  return new Promise((resolve, reject) => {
    const key = JSON.stringify(words);
    const asks = waiting.get(key) ?? [];
    if (!asks.length) {
      waiting.set(key, asks);
      setTimeout(() => flush(key, words));
    }
    asks.push({ traceId, spans, signal, resolve, reject });
  });
}

function flush(key: string, words: Words): void {
  const asks = live(waiting.get(key)!);
  waiting.delete(key);
  if (asks.length < FEW) return alone(words, asks);
  let part: Ask[] = [];
  let spans = 0;
  const send = () => {
    if (part.length > 1) void batch(words, part);
    else alone(words, part);
    part = [];
    spans = 0;
  };
  for (const a of asks) {
    if (a.spans > LONG) {
      alone(words, [a]);
      continue;
    }
    if (spans + a.spans > LIMIT || part.length === MOST_TRACES) send();
    part.push(a);
    spans += a.spans;
  }
  send();
}

/** One search per row. */
function alone(words: Words, asks: Ask[]): void {
  for (const a of live(asks)) a.resolve(one(words, a.traceId, a.signal));
}

const batch = (words: Words, asks: Ask[]) =>
  share(asks, (l) => alone(words, l), async (signal) => {
    const page = await slot(signal, () => search(words, { or: live(asks).map(({ traceId }) => ({ traceId })) }, LIMIT, signal));
    const first = new Map<string, SpanRef>();
    for (const s of page.spans) if (!first.has(s.traceId)) first.set(s.traceId, s);
    const cut: Ask[] = [];
    for (const a of asks) {
      const s = first.get(a.traceId);
      // The traces got more spans since the list was read, so the answer has a next page: its hit may be there.
      if (!s && page.nextCursor) cut.push(a);
      else a.resolve({ spans: s ? [s] : [] });
    }
    alone(words, cut);
  });
