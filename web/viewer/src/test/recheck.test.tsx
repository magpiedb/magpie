// The three small rests of the re-check of e934aff: N3 "No traces yet" shown for a store with traces while a new
// search loads; N4 the strip marked "Searching…" when only the count of the same view changed (live); N5 the
// sessions range controls not following the URL after Back.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const trace = (i: number) => ({ traceId: `t${i}`, rootSpanId: 's', startedAt: 1_796_000_000_000 + i, endedAt: 1_796_000_001_000 + i, name: `run-${i}`, spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0 });
const stats = (n: number) => ({ count: n, scanned: n, complete: true, failed: 0, ended: n, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: n, outputTokens: n, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] });

let traces = 3; // the store
let hold = { list: false, stats: false };
let release: () => void = () => {};
let held: Promise<void> = Promise.resolve();

beforeEach(() => {
  traces = 3;
  hold = { list: false, stats: false };
  held = new Promise((r) => (release = r));
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const body = init?.body ? String(init.body) : '';
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    const n = body.includes('zeroword') ? 0 : traces;
    if (path === '/v1/storage') return reply({ spans: traces, traces, diskBytes: 1 });
    if (path === '/v1/traces/find') {
      if (hold.list) await held;
      return reply({ count: n, traces: Array.from({ length: n }, (_, i) => trace(i)), nextCursor: null });
    }
    if (path === '/v1/traces/stats') {
      if (hold.stats) await held;
      return reply(stats(n));
    }
    if (path === '/v1/aggregate') return reply({ rows: [] });
    if (path === '/v1/sessions/find') return reply({ count: 0, sessions: [], nextCursor: null });
    return new Response('{}', { status: 404 });
  });
});

afterEach(() => {
  release();
  cleanup();
  vi.unstubAllGlobals();
});

async function show(path: string) {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => {
    render(
      <QueryClientProvider client={qc}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  return { router, qc };
}
const wait = (ms: number) => act(() => new Promise((r) => setTimeout(r, ms)));

describe('the rests of the re-check', () => {
  it('N3: an old "0 matches" is not shown as "No traces yet" while the new search loads', async () => {
    const { router } = await show('/?q=zeroword');
    await waitFor(() => expect(screen.getByTestId('list-subtitle').textContent).toContain('0 match your search'));
    hold.list = true;
    await act(async () => {
      await router.navigate({ to: '/', search: {} });
    });
    await wait(50);
    expect(screen.queryByTestId('empty-store')).toBeNull();
    await act(async () => release());
    await waitFor(() => expect(screen.getByTestId('list-subtitle').textContent).toBe('3 traces'));
  });

  it('N4: a new count of the same view does not mark the strip as of a previous search', async () => {
    const { qc } = await show('/');
    await waitFor(() => expect(screen.getByTestId('summary-title').textContent).toBe('For all 3 traces'));
    // A new trace comes (live): the list is asked again, and the strip of the new count is slow.
    traces = 4;
    hold.stats = true;
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ['traces'] });
    });
    await waitFor(() => expect(screen.getByTestId('list-subtitle').textContent).toBe('4 traces'));
    await wait(50);
    expect(screen.getByTestId('summary-title').textContent).not.toContain('Searching');
    expect(document.querySelector('[data-stale]')).toBeNull();
    await act(async () => release());
    await waitFor(() => expect(screen.getByTestId('summary-title').textContent).toBe('For all 4 traces'));
  });

  it('N5: after Back, the sessions controls show the range of the URL', async () => {
    const { router } = await show('/sessions?range=custom&from=2026-10-01T00%3A00&to=2026-10-02T00%3A00');
    await waitFor(() => expect((screen.getByLabelText('Time range') as HTMLSelectElement).value).toBe('custom'));
    await act(async () => {
      await router.navigate({ to: '/sessions', search: { range: '24h' } });
    });
    await waitFor(() => expect((screen.getByLabelText('Time range') as HTMLSelectElement).value).toBe('24h'));
    await act(async () => {
      router.history.back();
      await new Promise((r) => setTimeout(r, 50));
    });
    await waitFor(() => expect((screen.getByLabelText('Time range') as HTMLSelectElement).value).toBe('custom'));
    expect((screen.getByLabelText('From') as HTMLInputElement).value).toBe('2026-10-01T00:00');
    expect((screen.getByLabelText('To') as HTMLInputElement).value).toBe('2026-10-02T00:00');
  });
});
