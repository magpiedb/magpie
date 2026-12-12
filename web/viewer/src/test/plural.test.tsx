// One trace is "1 trace", not "1 traces" (D-H-7): the store size at the top, its title, and the title of a bar.

import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { Bars } from '../components/Summary';
import type { TraceStats } from '../lib/types';
import { routeTree } from '../router';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function storeSize(storage: object) {
  vi.stubGlobal('fetch', async (path: string) => {
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/storage') return reply(storage);
    if (path === '/v1/sessions/find') return reply({ count: 0, sessions: [], nextCursor: null });
    return new Response('{}', { status: 404 });
  });
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/sessions'] }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => {
    render(
      <QueryClientProvider client={qc}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  const size = await screen.findByTestId('store-size');
  return [size.textContent, size.querySelector('[title]')?.getAttribute('title')];
}

describe('one of a thing', () => {
  it('has no s in the size of the store', async () => {
    expect(await storeSize({ spans: 1, traces: 1, diskBytes: 1 })).toEqual(['1 trace · 1 span · 1 B', '1 trace, 1 span, 1 byte of store files on disk']);
  });

  it('and none or many have it', async () => {
    expect(await storeSize({ spans: 1_240_000, traces: 0, diskBytes: 2048 })).toEqual(['0 traces · 1.24 M spans · 2.05 KB', '0 traces, 1,240,000 spans, 2,048 bytes of store files on disk']);
  });

  it('has no s in the title of a bar', () => {
    const at = new Date(2026, 11, 4, 14, 0).getTime();
    const stats = { bucketMs: 3_600_000, to: at + 7_200_000, buckets: [{ at, count: 1, failed: 0 }, { at: at + 3_600_000, count: 2, failed: 1 }] } as unknown as TraceStats;
    render(<Bars stats={stats} endsNow={false} />);
    expect([...document.querySelectorAll('title')].map((t) => t.textContent)).toEqual(['2026-12-04 14:00:00: 1 trace, 0 failed', '2026-12-04 15:00:00: 2 traces, 1 failed']);
  });
});
