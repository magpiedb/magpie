// The list follows the search box as you type (D-ui-10): after a short pause, with the last word read as the start of
// a word; not on 1 or 2 letters; Enter still searches at once; what is typed is never overwritten by the answer; and
// a run of typing is one step of Back.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';
import { TYPE_PAUSE_MS } from '../pages/TracesPage';

const trace = { traceId: 't1', rootSpanId: 's', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, name: 'kettle-run', spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: 'user: my kettle', outputPreview: '' };
const stats = { count: 1, scanned: 1, complete: true, failed: 0, ended: 1, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: 1, outputTokens: 1, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] };

/** The `anySpan` of every list request (`/v1/traces/find` with a page of rows), in order. */
let finds: unknown[] = [];

beforeEach(() => {
  finds = [];
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/storage') return reply({ spans: 1, traces: 1, diskBytes: 1 });
    if (path === '/v1/traces/find') {
      if (body.limit === 0) return reply({ count: 1, traces: [] });
      finds.push(body.anySpan ?? null);
      return reply({ count: 1, traces: [trace], nextCursor: null });
    }
    if (path === '/v1/traces/stats') return reply(stats);
    if (path === '/v1/aggregate') return reply({ rows: [] });
    return new Response('{}', { status: 404 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function show() {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/'] }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => {
    render(
      <QueryClientProvider client={qc}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  await waitFor(() => expect(finds).toEqual([null]));
  return router;
}

const box = () => screen.getByTestId('search') as HTMLInputElement;
const type = (value: string) => fireEvent.change(box(), { target: { value } });
const wait = (ms: number) => act(() => new Promise((r) => setTimeout(r, ms)));
const prefix = (p: string) => [{ text: { prefix: p } }];

describe('the search box as you type', () => {
  it('searches when the typing stops, the last word as the start of a word', async () => {
    const router = await show();
    type('kett');
    await wait(TYPE_PAUSE_MS / 3);
    expect(finds).toEqual([null]); // not on every key
    await waitFor(() => expect(finds).toEqual([null, prefix('kett')]));
    expect(router.state.location.search).toEqual({ q: 'kett' });
  });

  it('waits on 1 or 2 letters; Enter searches at once, as before', async () => {
    await show();
    type('k');
    type('ke');
    await wait(TYPE_PAUSE_MS * 2);
    expect(finds).toEqual([null]);
    fireEvent.submit(box().closest('form')!);
    await waitFor(() => expect(finds).toEqual([null, [{ text: { words: 'ke' } }]]));
    // A pause after Enter sends nothing more.
    await wait(TYPE_PAUSE_MS * 2);
    expect(finds).toHaveLength(2);
  });

  it('keeps what was typed while the search was on its way', async () => {
    await show();
    type('kettle ');
    await waitFor(() => expect(finds).toEqual([null, prefix('kettle')]));
    await wait(50);
    expect(box().value).toBe('kettle '); // the space stays: the next word goes after it
  });

  it('makes one step of Back for a run of typing', async () => {
    const router = await show();
    type('kett');
    await waitFor(() => expect(finds).toHaveLength(2));
    type('kettle');
    await waitFor(() => expect(finds).toHaveLength(3));
    expect(router.state.location.search).toEqual({ q: 'kettle' });
    await act(async () => router.history.back());
    await waitFor(() => expect(router.state.location.search).toEqual({}));
    expect(box().value).toBe('');
  });

  it('keeps the step of a search when a pause sent nothing new', async () => {
    const router = await show();
    type('refund');
    fireEvent.submit(box().closest('form')!);
    await waitFor(() => expect(finds).toEqual([null, prefix('refund')]));
    type('refund ');
    await wait(TYPE_PAUSE_MS * 2); // the same search: nothing is sent
    expect(finds).toHaveLength(2);
    type('refund polic');
    await waitFor(() => expect(finds).toHaveLength(3));
    expect(router.state.location.search).toEqual({ q: 'refund polic' });
    await act(async () => router.history.back());
    await waitFor(() => expect(router.state.location.search).toEqual({ q: 'refund' }));
  });

  it('drops the waiting search when Back comes first', async () => {
    const router = await show();
    type('kett');
    await waitFor(() => expect(finds).toHaveLength(2));
    type('kettle');
    await act(async () => router.history.back());
    await wait(TYPE_PAUSE_MS * 2);
    expect(router.state.location.search).toEqual({});
    expect(box().value).toBe('');
    expect(finds).not.toContainEqual(prefix('kettle')); // the waiting search was dropped (the whole list may load again)
  });
});
