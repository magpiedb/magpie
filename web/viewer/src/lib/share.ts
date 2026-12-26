// What the rows of a table need to share their requests (lib/models.ts, lib/firstHit.ts). A browser sends at most 6
// requests at once to one server (HTTP/1.1), so one request per row makes a long table wait.

import type { QueryClient } from '@tanstack/react-query';
import { ApiError } from './api';

/** One row that waits for its answer. */
export interface Ask<T> {
  signal: AbortSignal;
  resolve: (r: T | Promise<T>) => void;
  reject: (e: unknown) => void;
}

/** Fewer rows than this ask one by one: a new trace of the live list stays one request. */
export const FEW = 8;
/** The most requests of batches at once: the browser keeps 2 of its 6 connections for the rest of the page. */
const AT_ONCE = 4;

/** The last try (`retry`, api.ts) is the row's own: what stops only the large request does not leave a table empty. */
export const lastTry = (client: QueryClient, queryKey: readonly unknown[]) => (client.getQueryState(queryKey)?.fetchFailureCount ?? 0) >= 2;

/** A row that left the page, or that an API key change stopped (`resetAnswers`), asks for nothing. */
export const live = <A extends Ask<never>>(asks: A[]) => asks.filter((a) => !a.signal.aborted);

/** Runs the shared requests of `asks`. `alone`: one request per row, for an answer that no retry can change. */
export async function share<A extends Ask<never>>(asks: A[], alone: (asks: A[]) => void, run: (signal: AbortSignal) => Promise<void>): Promise<void> {
  // The requests stop when no row waits for them any more; one row that leaves stops nothing.
  const stop = new AbortController();
  const left = () => {
    if (!live(asks).length) stop.abort();
  };
  for (const a of asks) a.signal.addEventListener('abort', left);
  try {
    await run(stop.signal);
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

let running = 0;
const queue: (() => void)[] = [];

/** Runs `f` when fewer than AT_ONCE run; not at all when `signal` stopped it before its turn. */
export async function slot<T>(signal: AbortSignal, f: () => Promise<T>): Promise<T> {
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
