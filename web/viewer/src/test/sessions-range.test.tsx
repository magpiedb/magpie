// Sessions keep v1's custom time range (review of 4159e69, item 6): a link with range=custom, from and to asks for
// those sessions, and the page shows the two fields.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const bodies: Record<string, unknown>[] = [];

beforeEach(() => {
  bodies.length = 0;
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/sessions/find') {
      bodies.push(JSON.parse(String(init?.body)));
      return reply({ count: 0, sessions: [], nextCursor: null });
    }
    if (path === '/v1/storage') return reply({ spans: 0, traces: 0, diskBytes: 1 });
    return new Response('{}', { status: 404 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('sessions', () => {
  it('take a custom time range from the link', async () => {
    const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/sessions?range=custom&from=2026-10-01T00%3A00&to=2026-10-02T00%3A00'] }) });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    await act(async () => {
      render(
        <QueryClientProvider client={qc}>
          <RouterProvider router={router} />
        </QueryClientProvider>,
      );
    });
    await waitFor(() => expect(bodies.length).toBeGreaterThan(0));
    const filter = bodies.at(-1)!.filter as { from?: number; to?: number };
    expect(filter.from).toBe(new Date('2026-10-01T00:00').getTime());
    expect(filter.to).toBe(new Date('2026-10-02T00:00').getTime());
    expect((screen.getByLabelText('From') as HTMLInputElement).value).toBe('2026-10-01T00:00');
    expect((screen.getByLabelText('To') as HTMLInputElement).value).toBe('2026-10-02T00:00');
  });
});
