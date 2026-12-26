// The model column asks for many rows in a few requests (lib/models.ts): the same models in the same order as one
// request per row, and the number of requests. The fake server groups made-up spans as `Store::aggregate_query` does
// (rows by key; a span with no model has the key null).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider, QueryObserver } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { closeKeyDialog, resetAnswers, retry } from '../lib/api';
import { modelsOf, type ModelRows } from '../lib/models';
import { routeTree } from '../router';

interface Body {
  filter: { traceId?: string; model?: string; or?: { traceId: string }[] };
  groupBy: { field: 'model' | 'traceId' };
  limit?: number;
}
type Spans = Record<string, (string | null)[]>;

let store: Spans = {};
let calls: { body: Body; auth?: string; signal?: AbortSignal }[] = [];
let atOnce = 0;
let mostAtOnce = 0;
/** A test's own answer to a request; undefined: the store answers. */
let answer: (b: Body, n: number, auth?: string) => Response | undefined | Promise<Response | undefined> = () => undefined;
const reply = (v: unknown, status = 200) => new Response(JSON.stringify(v), { status });
const no = (status: number) => reply({ error: 'no' }, status);

function rowsOf(b: Body) {
  const ids = b.filter.traceId ? [b.filter.traceId] : [...new Set(b.filter.or!.map((f) => f.traceId))];
  const counts = new Map<string | null, number>();
  for (const id of ids)
    for (const m of store[id] ?? []) {
      if (b.filter.model !== undefined && m !== b.filter.model) continue;
      const k = b.groupBy.field === 'model' ? m : id;
      counts.set(k, (counts.get(k) ?? 0) + 1);
    }
  const keys = [...counts.keys()].sort((x, y) => (x === null ? 1 : y === null ? -1 : x < y ? -1 : 1));
  return keys.slice(0, b.limit).map((key) => ({ key, count: counts.get(key)!, sums: [] }));
}

const find = () =>
  Object.keys(store).map((traceId) => ({ traceId, rootSpanId: 's', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, name: 'n', spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: '', outputPreview: '' }));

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
    if (path !== '/v1/aggregate') return no(404);
    const body = JSON.parse(init.body as string) as Body;
    const signal = init.signal ?? undefined;
    signal?.throwIfAborted();
    calls.push({ body, auth, signal });
    mostAtOnce = Math.max(mostAtOnce, ++atOnce);
    try {
      const own = await answer(body, calls.length, auth);
      await new Promise((r) => setTimeout(r, 2));
      signal?.throwIfAborted();
      return own ?? reply({ rows: rowsOf(body) });
    } finally {
      atOnce--;
    }
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const client = () => new QueryClient({ defaultOptions: { queries: { retry, retryDelay: 1 } } });
const key = (id: string) => ['models', id] as const;
const ask = (qc: QueryClient, ids: string[]) => Promise.all(ids.map((id) => qc.fetchQuery({ queryKey: key(id), queryFn: modelsOf, retry, retryDelay: 1 })));
/** What one request per row shows: no row of no model, count descending, ties as the server sent them. */
const shown = (r: ModelRows) => r.rows.filter((x) => typeof x.key === 'string').sort((a, b) => b.count - a.count).map((x) => x.key);
const wanted = (id: string) => shown({ rows: rowsOf({ filter: { traceId: id }, groupBy: { field: 'model' } }) });
const perRow = () => calls.filter((c) => c.body.filter.traceId).length;

/** `n` traces over `models` names: ties, several models, spans with no model, and every 7th trace with no model. */
function fill(n: number, models: number) {
  for (let i = 0; i < n; i++) {
    const m = (j: number) => `m${String((i + j) % models).padStart(3, '0')}`;
    store[`t${i}`] = i % 7 === 0 ? [null] : [null, m(3), m(0), m(1), ...(i % 2 ? [m(1)] : [])];
  }
  return Object.keys(store);
}

describe('the models of many rows', () => {
  it('50 rows: one request, and one per model; the same models in the same order', async () => {
    const ids = fill(50, 6);
    const got = await ask(client(), ids);
    expect(calls.length).toBe(7);
    expect(got.map(shown)).toEqual(ids.map(wanted));
    expect(shown(got[0])).toEqual([]);
    expect(mostAtOnce).toBeLessThanOrEqual(4);
  });

  it('fewer than 8 rows: one request per row, as before', async () => {
    const ids = fill(8, 6);
    await ask(client(), ids.slice(0, 1));
    expect(calls.map((c) => c.body)).toEqual([{ filter: { traceId: 't0' }, groupBy: { field: 'model' } }]);
    calls = [];
    await ask(client(), ids.slice(0, 7));
    expect([calls.length, perRow()]).toEqual([7, 7]);
  });

  it('520 rows: at most 500 ids in a request, at most 4 requests at once', async () => {
    const ids = fill(520, 5);
    const got = await ask(client(), ids);
    expect(got.map(shown)).toEqual(ids.map(wanted));
    expect(calls.length).toBe(12);
    expect(Math.max(...calls.map((c) => c.body.filter.or!.length))).toBe(500);
    expect(mostAtOnce).toBe(4);
  });

  it('more models than a quarter of the rows: one request per row, and no model is missing', async () => {
    const ids = fill(50, 13);
    const got = await ask(client(), ids);
    expect([calls.length, perRow()]).toEqual([51, 50]);
    expect(got.map(shown)).toEqual(ids.map(wanted));
    // At the limit: 12 models and the row of no model.
    store = {};
    calls = [];
    fill(50, 12);
    expect((await ask(client(), ids)).map(shown)).toEqual(ids.map(wanted));
    expect([calls.length, perRow()]).toEqual([13, 0]);
    // Never more than 25 models, also for many rows.
    store = {};
    calls = [];
    const many = fill(300, 26);
    expect((await ask(client(), many)).map(shown)).toEqual(many.map(wanted));
    expect([calls.length, perRow()]).toEqual([301, 300]);
  });

  it('a filter by model that finds fewer spans than the sum: one request per row', async () => {
    const ids = fill(50, 3);
    answer = (b) => (b.filter.model === 'm001' ? reply({ rows: [] }) : undefined);
    expect((await ask(client(), ids)).map(shown)).toEqual(ids.map(wanted));
    expect(perRow()).toBe(50);
  });

  it('a commit between the requests of a batch: one request per row, never the old models with the new', async () => {
    const ids = fill(50, 3);
    const before = store[ids[0]];
    store[ids[0]] = [];
    let came = false;
    answer = async (b) => {
      // The answers of the other models are made first, then the commit comes, then the answer of m001.
      if (b.filter.model === 'm001' && !came) {
        await new Promise((r) => setTimeout(r, 20));
        came = true;
        store[ids[0]] = [...before, 'm000', 'm001'];
      }
      return undefined;
    };
    const got = (await ask(client(), ids)).map(shown);
    expect(came).toBe(true);
    expect(got[0]).toEqual(wanted(ids[0]));
  });

  it('a request that fails once is asked again, as a batch', async () => {
    const ids = fill(50, 3);
    answer = (_, n) => (n === 3 ? no(503) : undefined);
    expect((await ask(client(), ids)).map(shown)).toEqual(ids.map(wanted));
    expect(perRow()).toBe(0);
    expect(calls.length).toBeLessThanOrEqual(8);
  });

  it('batches that always fail end in one request per row', async () => {
    const ids = fill(50, 3);
    answer = (b) => (b.filter.or ? no(503) : undefined);
    expect((await ask(client(), ids)).map(shown)).toEqual(ids.map(wanted));
    expect([calls.length, perRow()]).toEqual([52, 50]);
  });

  it('a server that refuses the list gets one request per row; a refused key does not', async () => {
    const ids = fill(50, 3);
    answer = (b) => (b.filter.or ? no(413) : undefined);
    expect((await ask(client(), ids)).map(shown)).toEqual(ids.map(wanted));
    expect([calls.length, perRow()]).toEqual([51, 50]);
    calls = [];
    answer = () => no(401);
    await expect(ask(client(), ids)).rejects.toThrow('no');
    closeKeyDialog();
    expect(calls.length).toBe(1);
  });

  it('a row that leaves stops nothing for the others; when all leave, the requests stop', async () => {
    const ids = fill(20, 3);
    const qc = client();
    let open = () => {};
    const gate = new Promise<void>((r) => (open = r));
    answer = async () => void (await gate);
    const off = ids.map((id) => new QueryObserver(qc, { queryKey: key(id), queryFn: modelsOf }).subscribe(() => {}));
    await waitFor(() => expect(calls.length).toBe(1));
    off[1]();
    open();
    await waitFor(() => expect(qc.getQueryData<ModelRows>(key('t19'))).toBeDefined());
    expect(ids.filter((id) => qc.getQueryData(key(id))).length).toBe(19);
    expect(calls.length).toBe(4);
    off.forEach((f) => f());

    calls = [];
    answer = () => new Promise(() => {});
    const again = client();
    const offs = ids.map((id) => new QueryObserver(again, { queryKey: key(id), queryFn: modelsOf }).subscribe(() => {}));
    await waitFor(() => expect(calls.length).toBe(1));
    offs.forEach((f) => f());
    expect(calls[0].signal!.aborted).toBe(true);
  });

  it('a key change: a batch of the old key is not sent, or stops, and fills nothing', async () => {
    const ids = fill(20, 3);
    const qc = client();
    // Not sent yet: the rows of the old key ask for nothing.
    const early = ask(qc, ids).catch(() => 'stopped');
    resetAnswers(qc);
    expect(await early).toBe('stopped');
    await new Promise((r) => setTimeout(r, 10));
    expect(calls.length).toBe(0);
    // On its way, with an answer that comes late: the new rows get the answers of the new key only.
    sessionStorage.setItem('magpie.apiKey', 'old');
    let open = () => {};
    const gate = new Promise<void>((r) => (open = r));
    answer = async (b, _, auth) => {
      if (auth !== 'Bearer old') return undefined;
      await gate;
      return reply({ rows: b.groupBy.field === 'model' ? [{ key: 'secret', count: 20, sums: [] }] : ids.map((k) => ({ key: k, count: 1, sums: [] })) });
    };
    const old = ask(qc, ids).catch(() => 'stopped');
    await waitFor(() => expect(calls.length).toBe(1));
    resetAnswers(qc);
    sessionStorage.setItem('magpie.apiKey', 'new');
    const fresh = ask(qc, ids);
    open();
    expect(await old).toBe('stopped');
    expect((await fresh).map(shown)).toEqual(ids.map(wanted));
    await new Promise((r) => setTimeout(r, 20));
    expect(JSON.stringify(ids.map((id) => qc.getQueryData(key(id))))).not.toContain('secret');
    expect(calls.filter((c) => c.auth === 'Bearer old').length).toBe(1);
  });
});

it('the trace list shows the models of 50 rows with 7 requests, and none when the rows come back within a minute', async () => {
  const ids = fill(50, 6);
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/'] }) });
  await act(async () => {
    render(
      <QueryClientProvider client={client()}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  await waitFor(() => expect(screen.getAllByTestId('trace-row').length).toBe(50));
  // The cell shows the first model and "+n"; its title has them all.
  const cells = () => screen.getAllByTestId('trace-row').map((r) => r.children[3].getAttribute('title') ?? r.children[3].textContent);
  await waitFor(() => expect(cells()).toEqual(ids.map((id) => wanted(id).join(', ') || '—')));
  expect(calls.length).toBe(7);
  await act(() => router.navigate({ to: '/sessions' }));
  expect(screen.queryAllByTestId('trace-row').length).toBe(0);
  fireEvent.click(screen.getByRole('link', { name: 'Traces' }));
  await waitFor(() => expect(cells()).toEqual(ids.map((id) => wanted(id).join(', ') || '—')));
  expect(calls.length).toBe(7);
});
