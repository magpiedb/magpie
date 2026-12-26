// The rows of a list share the searches for their first matching step (lib/firstHit.ts): the same step as one search
// per row, and the number of requests. The fake server answers as `Store::search_query` does: the spans that match,
// oldest first, cut at `limit`, with a cursor when there are more.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider, QueryObserver } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { closeKeyDialog, resetAnswers, retry } from '../lib/api';
import { firstHitOf } from '../lib/firstHit';
import { modelsOf } from '../lib/models';
import type { Text } from '../lib/types';
import { routeTree } from '../router';

interface Body {
  filter: { text?: Text; and?: { text: Text }[]; traceId?: string; or?: { traceId: string }[] };
  sort: string;
  limit: number;
}
/** A span: its start, and the words that it has. */
interface Step {
  at: number;
  words: string;
}

let store: Record<string, Step[]> = {};
let calls: { path: string; body: Body; auth?: string; signal?: AbortSignal }[] = [];
let atOnce = 0;
let mostAtOnce = 0;
/** A test's own answer to a request; undefined: the store answers. */
let answer: (b: Body, n: number, auth?: string) => Response | undefined | Promise<Response | undefined> = () => undefined;
const reply = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status });
const no = (status: number) => reply({ error: 'no' }, status);

/** The words that a step must have: the parts of the filter. */
const parts = (b: Body) => (b.filter.and ?? [{ text: b.filter.text! }]).map((f) => Object.values(f.text)[0] as string);
function hits(b: Body) {
  const ids = b.filter.traceId ? [b.filter.traceId] : [...new Set(b.filter.or!.map((f) => f.traceId))];
  const all = ids
    .flatMap((traceId) => (store[traceId] ?? []).map((s, i) => ({ traceId, spanId: `${traceId}-${i}`, startedAt: s.at, words: s.words })))
    .filter((s) => parts(b).every((w) => s.words.includes(w)))
    .sort((x, y) => x.startedAt - y.startedAt || (x.spanId < y.spanId ? -1 : 1));
  const spans = all.slice(0, b.limit).map(({ traceId, spanId, startedAt }) => ({ traceId, spanId, startedAt }));
  return { spans, nextCursor: all.length > b.limit ? 'c' : null };
}
const find = () =>
  Object.keys(store).map((traceId) => ({ traceId, rootSpanId: 's', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, name: 'n', spanCount: store[traceId].length, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: '', outputPreview: '' }));

beforeEach(() => {
  store = {};
  calls = [];
  atOnce = mostAtOnce = 0;
  answer = () => undefined;
  sessionStorage.clear();
  localStorage.setItem('magpie.live', 'off');
  vi.stubGlobal('fetch', async (path: string, init: RequestInit = {}) => {
    const auth = (init.headers as Record<string, string>).authorization;
    if (path === '/v1/traces/find') return reply({ count: find().length, traces: find(), nextCursor: null });
    const span = /^\/v1\/traces\/(.+)\/spans\/(.+)$/.exec(path);
    if (span) return reply({ traceId: span[1], spanId: span[2], kind: 'tool_call', name: `step ${span[2]}`, startedAt: 1, input: store[span[1]][+span[2].split('-')[1]].words });
    if (path !== '/v1/search' && path !== '/v1/aggregate') return no(404);
    const body = JSON.parse(init.body as string) as Body;
    const signal = init.signal ?? undefined;
    signal?.throwIfAborted();
    calls.push({ path, body, auth, signal });
    mostAtOnce = Math.max(mostAtOnce, ++atOnce);
    try {
      // As a real fetch: an abort ends the request at once.
      const stopped = new Promise<never>((_, stop) => {
        if (signal) signal.onabort = () => stop(signal.reason);
      });
      const own = await Promise.race([answer(body, calls.length, auth), stopped]);
      await new Promise((r) => setTimeout(r, 2));
      signal?.throwIfAborted();
      return own ?? reply(path === '/v1/search' ? hits(body) : { rows: [] });
    } finally {
      atOnce--;
    }
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const client = () => new QueryClient({ defaultOptions: { queries: { retry, retryDelay: 1 } } });
const key = (id: string, q = 'loop') => ['first-hit', id, q] as const;
/** `count`: what the list says; the default is the number of the store. */
const query = (id: string, q = 'loop', count = store[id].length) => ({ queryKey: key(id, q), queryFn: (c: Parameters<typeof firstHitOf>[0]) => firstHitOf(c, count) });
const ask = (qc: QueryClient, ids: string[], q?: string, count?: number) => Promise.all(ids.map((id) => qc.fetchQuery(query(id, q, count)).then((r) => r.spans[0]?.spanId)));
const wanted = (id: string, q = 'loop') => hits({ filter: { text: { prefix: q }, traceId: id }, sort: 'oldest', limit: 1 }).spans[0]?.spanId;
const perRow = () => calls.filter((c) => c.body.filter.traceId).length;
const most = () => Math.max(...calls.map((c) => c.body.filter.or?.length ?? 1));

/** `n` traces of `steps` steps, all at the same time; the words come in step 2 and in every later step. Every 7th trace has no match. */
function fill(n: number, steps: number) {
  for (let i = 0; i < n; i++) store[`t${i}`] = Array.from({ length: steps }, (_, j) => ({ at: j * 10 + (i % 3), words: j < 2 ? 'start' : i % 7 ? 'loop word' : 'word' }));
  return Object.keys(store);
}

describe('the first match of many rows', () => {
  it('50 short runs: 2 searches, each row its own first step, none for a run with no match', async () => {
    const ids = fill(50, 10);
    expect(await ask(client(), ids)).toEqual(ids.map((id) => wanted(id)));
    expect([calls.length, perRow()]).toEqual([2, 0]);
    expect(calls[0].body).toEqual({ filter: { text: { prefix: 'loop' }, or: ids.slice(0, 40).map((traceId) => ({ traceId })) }, sort: 'oldest', limit: 400 });
  });

  it('loops that match in every step: no answer is cut, whatever the order of the runs', async () => {
    const ids = fill(50, 81);
    expect(await ask(client(), ids)).toEqual(ids.map((id) => wanted(id)));
    expect([calls.length, perRow(), most()]).toEqual([13, 0, 4]);
  });

  it('a very long run asks alone, and takes no place in the searches of the others', async () => {
    const ids = fill(50, 10);
    store.t5 = Array.from({ length: 4001 }, (_, j) => ({ at: j - 5000, words: 'loop' }));
    expect(await ask(client(), ids)).toEqual(ids.map((id) => wanted(id)));
    expect([calls.length, perRow()]).toEqual([3, 1]);
    expect(calls.find((c) => c.body.filter.traceId)!.body).toEqual({ filter: { text: { prefix: 'loop' }, traceId: 't5' }, sort: 'oldest', limit: 1 });
  });

  it('at most 50 runs in a search', async () => {
    const ids = fill(120, 1);
    await ask(client(), ids);
    expect(calls.map((c) => c.body.filter.or?.length)).toEqual([50, 50, 20]);
  });

  it('fewer than 8 rows: one search per row, as before', async () => {
    const ids = fill(8, 5);
    await ask(client(), ids.slice(0, 7));
    expect([calls.length, perRow()]).toEqual([7, 7]);
  });

  it('a run that grew since the list was read: a row that the cut answer does not have asks alone', async () => {
    const ids = fill(20, 4);
    // The list says 4 spans; t1 now has 600 hits, all before those of the others.
    store.t1 = Array.from({ length: 600 }, (_, j) => ({ at: j - 1000, words: 'loop' }));
    expect(await ask(client(), ids, 'loop', 4)).toEqual(ids.map((id) => wanted(id)));
    expect([calls.length, perRow()]).toEqual([20, 19]);
  });

  it('two searches in one tick do not mix', async () => {
    const ids = fill(20, 5);
    const qc = client();
    const [a, b] = await Promise.all([ask(qc, ids, 'loop'), ask(qc, ids, 'word')]);
    expect(a).toEqual(ids.map((id) => wanted(id, 'loop')));
    expect(b).toEqual(ids.map((id) => wanted(id, 'word')));
    expect(a).not.toEqual(b);
    expect(calls.map((c) => parts(c.body)[0])).toEqual(['loop', 'word']);
  });

  it('600 rows in one tick: at most 4 searches at once, together with the requests of the models', async () => {
    const ids = fill(600, 20);
    const qc = client();
    const models = Promise.all(ids.map((id) => qc.fetchQuery({ queryKey: ['models', id] as const, queryFn: modelsOf })));
    expect(await ask(qc, ids)).toEqual(ids.map((id) => wanted(id)));
    await models;
    expect(calls.filter((c) => c.path === '/v1/search').length).toBe(30);
    expect([perRow(), mostAtOnce]).toEqual([0, 4]);
  });

  const http2 = () => vi.spyOn(performance, 'getEntriesByType').mockReturnValue([{ nextHopProtocol: 'h2' } as PerformanceNavigationTiming]);

  it.each([
    ['a prefix', 'loo*', { text: { prefix: 'loo' } }],
    ['a last word (a prefix)', 'loop', { text: { prefix: 'loop' } }],
    ['words', 'loop model:m', { text: { words: 'loop' } }],
    ['a phrase', '"loop word"', { text: { phrase: 'loop word' } }],
    ['a phrase with a * in it', '"*loop*"', { text: { phrase: '*loop*' } }],
  ])('HTTP/2, %s: the browser sends all at once, so each row asks alone', async (_, q, text) => {
    const ids = fill(50, 10);
    http2();
    await ask(client(), ids, q);
    expect([calls.length, perRow()]).toEqual([50, 50]);
    expect(calls[0].body.filter).toEqual({ ...text, traceId: 't0' });
  });

  it.each([
    ['a piece of a word', '*oop*', { text: { contains: 'oop' } }],
    ['a word and a piece', 'loop *wor', { and: [{ text: { words: 'loop' } }, { text: { contains: 'wor' } }] }],
  ])('HTTP/2, %s: each search walks the word list, so the rows share', async (_, q, text) => {
    const ids = fill(50, 10);
    http2();
    const first = ids.map((_, i) => (i % 7 ? `t${i}-2` : undefined));
    expect(await ask(client(), ids, q)).toEqual(first);
    expect([calls.length, perRow()]).toEqual([2, 0]);
    expect(calls[0].body.filter).toEqual({ ...text, or: ids.slice(0, 40).map((traceId) => ({ traceId })) });
  });

  it('HTTP/2, a piece of a word: the last try of each row is its own', async () => {
    const ids = fill(20, 10);
    http2();
    answer = (b) => (b.filter.or ? no(503) : undefined);
    expect(await ask(client(), ids, '*oop*')).toEqual(ids.map((_, i) => (i % 7 ? `t${i}-2` : undefined)));
    expect([calls.length, perRow()]).toEqual([22, 20]);
  });
});

describe('a shared search that fails', () => {
  it.each([400, 413, 422])('%i: one search per row at once', async (status) => {
    const ids = fill(20, 10);
    answer = (b) => (b.filter.or ? no(status) : undefined);
    expect(await ask(client(), ids)).toEqual(ids.map((id) => wanted(id)));
    expect([calls.length, perRow()]).toEqual([21, 20]);
  });

  it.each([401, 403])('%i: the key was refused, so no row asks again', async (status) => {
    const ids = fill(20, 10);
    answer = () => no(status);
    await expect(ask(client(), ids)).rejects.toThrow('no');
    closeKeyDialog();
    await new Promise((r) => setTimeout(r, 20));
    expect(calls.length).toBe(1);
  });

  it.each([429, 503])('%i always: shared again, then the last try of each row is its own', async (status) => {
    const ids = fill(20, 10);
    answer = (b) => (b.filter.or ? no(status) : undefined);
    expect(await ask(client(), ids)).toEqual(ids.map((id) => wanted(id)));
    expect([calls.length, perRow()]).toEqual([22, 20]);
  });
});

describe('rows that leave', () => {
  const watch = (qc: QueryClient, ids: string[]) => ids.map((id) => new QueryObserver(qc, query(id)).subscribe(() => {}));

  it('one row that leaves stops nothing; when all leave, the search stops', async () => {
    const ids = fill(20, 10);
    let open = () => {};
    const gate = new Promise<void>((r) => (open = r));
    answer = async () => void (await gate);
    const qc = client();
    const off = watch(qc, ids);
    await waitFor(() => expect(calls.length).toBe(1));
    off[1]();
    expect(calls[0].signal!.aborted).toBe(false);
    open();
    await waitFor(() => expect(ids.filter((id) => qc.getQueryData(key(id))).length).toBe(19));
    expect(calls.length).toBe(1);
    off.forEach((f) => f());

    calls = [];
    answer = () => new Promise(() => {});
    const offs = watch(client(), ids);
    await waitFor(() => expect(calls.length).toBe(1));
    offs.forEach((f) => f());
    expect(calls[0].signal!.aborted).toBe(true);
  });

  it('no listener stays on the signal of a row', async () => {
    const add = vi.spyOn(AbortSignal.prototype, 'addEventListener');
    const remove = vi.spyOn(AbortSignal.prototype, 'removeEventListener');
    await ask(client(), fill(20, 10));
    const signals = (m: { mock: { contexts: unknown[] } }) => m.mock.contexts.filter((c) => c !== calls[0].signal);
    expect(signals(add).length).toBe(20);
    expect(signals(remove)).toEqual(signals(add));
  });

  it('a search that waits for its turn leaves out the rows that left, and is not sent when all left', async () => {
    const ids = fill(240, 10); // 6 searches of 40 rows: 4 are sent, 2 wait
    let open = () => {};
    const gate = new Promise<void>((r) => (open = r));
    answer = async () => void (await gate);
    const off = watch(client(), ids);
    await waitFor(() => expect(calls.length).toBe(4));
    for (const f of [...off.slice(161, 200), ...off.slice(200)]) f();
    open();
    await waitFor(() => expect(calls.length).toBe(5));
    await new Promise((r) => setTimeout(r, 20));
    expect(calls.length).toBe(5);
    expect(calls[4].body.filter.or).toEqual([{ traceId: 't160' }]);
    off.forEach((f) => f());
  });

  it('a key change: a search of the old key is not sent, or stops, and fills nothing', async () => {
    const ids = fill(20, 10);
    const qc = client();
    const early = ask(qc, ids).catch(() => 'stopped');
    resetAnswers(qc);
    expect(await early).toBe('stopped');
    await new Promise((r) => setTimeout(r, 10));
    expect(calls.length).toBe(0);
    sessionStorage.setItem('magpie.apiKey', 'old');
    let open = () => {};
    const gate = new Promise<void>((r) => (open = r));
    answer = async (_, __, auth) => {
      if (auth !== 'Bearer old') return undefined;
      await gate;
      return reply({ spans: ids.map((traceId) => ({ traceId, spanId: 'secret', startedAt: 1 })), nextCursor: null });
    };
    const old = ask(qc, ids).catch(() => 'stopped');
    await waitFor(() => expect(calls.length).toBe(1));
    resetAnswers(qc);
    sessionStorage.setItem('magpie.apiKey', 'new');
    const fresh = ask(qc, ids);
    open();
    expect(await old).toBe('stopped');
    expect(await fresh).toEqual(ids.map((id) => wanted(id)));
    expect(calls.map((c) => c.auth)).toEqual(['Bearer old', 'Bearer new']);
  });
});

it('the trace list shows the first matching step of 50 rows with 2 searches', async () => {
  const ids = fill(50, 10);
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/?q=loop'] }) });
  await act(async () => {
    render(
      <QueryClientProvider client={client()}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  const lines = () => screen.getAllByTestId('trace-row').map((r) => r.querySelector('[data-testid=trace-match]')?.textContent);
  await waitFor(() => expect(lines()).toEqual(ids.map((id) => (wanted(id) ? `step ${wanted(id)}  ›  loop word` : undefined))));
  const searches = calls.filter((c) => c.path === '/v1/search');
  expect(searches.map((c) => c.body.filter.or?.length)).toEqual([40, 10]);
});
