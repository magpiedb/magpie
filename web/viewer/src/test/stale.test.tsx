// A new search that is slow must never show the old results as its own (review of 4159e69, item 3): while it runs,
// the old rows and numbers are marked as the previous search's, and the counts and the summary title are not
// shown for the new words.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const trace = (i: number) => ({ traceId: `t${i}`, rootSpanId: 's', startedAt: 1_796_000_000_000 + i, endedAt: 1_796_000_001_000 + i, name: `refund-run-${i}`, spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: 'user: my refund', outputPreview: '' });
const stats = (n: number) => ({ count: n, scanned: n, complete: true, failed: 0, ended: n, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: n, outputTokens: n, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] });

let release: () => void = () => {};
let held: Promise<void> = Promise.resolve();

beforeEach(() => {
  held = new Promise((r) => (release = r));
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const body = init?.body ? String(init.body) : '';
    const slow = body.includes('reviewnomatch');
    if (slow) await held; // the new search answers only when the test says so
    const n = slow ? 0 : 3;
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/storage') return reply({ spans: 3, traces: 3, diskBytes: 1 });
    if (path === '/v1/traces/find') return reply(body.includes('"limit":0') ? { count: 3, traces: [] } : { count: n, traces: Array.from({ length: n }, (_, i) => trace(i)), nextCursor: null });
    if (path === '/v1/traces/stats') return reply(stats(n));
    if (path === '/v1/aggregate') return reply({ rows: [] });
    if (path === '/v1/sessions/find') {
      const m = body.includes('user-slow') ? 0 : 2;
      if (body.includes('user-slow')) await held;
      return reply({ count: m, sessions: Array.from({ length: m }, (_, i) => ({ sessionId: `s${i}`, userId: 'u', startedAt: 1, endedAt: 2, traceCount: 1, spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0 })), nextCursor: null });
    }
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
  return router;
}

describe('a slow new search', () => {
  it('of sessions never shows the old rows as its own', async () => {
    const router = await show('/sessions');
    await waitFor(() => expect(screen.getByTestId('sessions-subtitle').textContent).toBe('2 sessions, newest first'));
    await act(async () => {
      await router.navigate({ to: '/sessions', search: { user: 'user-slow' } });
    });
    await act(() => new Promise((r) => setTimeout(r, 50)));
    expect(screen.getByTestId('sessions-subtitle').textContent).not.toContain('2 sessions');
    for (const row of screen.queryAllByTestId('session-row')) expect(row.closest('[data-stale]')).not.toBeNull();
    await act(async () => release());
    await waitFor(() => expect(screen.getByTestId('sessions-subtitle').textContent).toBe('0 sessions, newest first'));
    expect(document.querySelector('[data-stale]')).toBeNull();
  });


  it('never shows the old results as its own', async () => {
    const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/?q=refund'] }) });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    await act(async () => {
      render(
        <QueryClientProvider client={qc}>
          <RouterProvider router={router} />
        </QueryClientProvider>,
      );
    });
    await waitFor(() => expect(screen.getByTestId('list-subtitle').textContent).toContain('3 match your search'));
    await waitFor(() => expect(screen.getByTestId('summary-title').textContent).toBe('For the 3 matching traces'));
    fireEvent.change(screen.getByTestId('search'), { target: { value: 'reviewnomatch' } });
    fireEvent.submit(screen.getByTestId('search').closest('form')!);
    await act(() => new Promise((r) => setTimeout(r, 50)));
    // The new search runs: nothing says "3 match" or "the 3 matching traces" for it, and the old rows are marked.
    expect(screen.getByTestId('list-subtitle').textContent).not.toContain('3 match');
    expect(screen.queryByTestId('summary-title')?.textContent ?? '').not.toContain('3 matching');
    for (const row of screen.queryAllByTestId('trace-row')) expect(row.closest('[data-stale]')).not.toBeNull();
    expect(screen.queryByTestId('search-time')).toBeNull();
    // Its answer comes: no match.
    await act(async () => release());
    await waitFor(() => expect(screen.getByTestId('list-subtitle').textContent).toContain('0 match your search'));
    expect(screen.queryAllByTestId('trace-row')).toHaveLength(0);
    await waitFor(() => expect(document.querySelector('[data-stale]')).toBeNull()); // the strip of the new search came too
  });
});
