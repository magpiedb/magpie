// Long Raw JSON can be opened to its end (review of 4159e69, item 4): it is folded after 1,400 characters, as a long
// message, and has the same "Show all" control.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const long = 'word '.repeat(4000) + 'THE-END-MARKER';
const span = { traceId: 't1', spanId: 's1', kind: 'agent_run', name: 'long', startedAt: 1, endedAt: 2, input: long };

beforeEach(() => {
  vi.stubGlobal('fetch', async (path: string) => {
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/storage') return reply({ spans: 1, traces: 1, diskBytes: 1 });
    if (path === '/v1/traces/find') return reply({ count: 1, traces: [{ traceId: 't1', rootSpanId: 's1', startedAt: 1, endedAt: 2, name: 'long', spanCount: 1, errorCount: 0, inputTokens: 0, outputTokens: 0, costNanos: 0 }] });
    if (path.startsWith('/v1/traces/t1/spans?')) return reply({ count: 1, spans: [{ spanId: 's1', parentSpanId: null, name: 'long', kind: 'agent_run', startedAt: 1, endedAt: 2, hasError: false, inputTokens: 0, outputTokens: 0 }] });
    if (path === '/v1/traces/t1/spans/s1') return reply(span);
    if (path === '/v1/traces/t1/scores') return reply({ scores: [] });
    return new Response('{}', { status: 404 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe('Raw', () => {
  it('folds a long span and opens it to its end', async () => {
    const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: ['/trace/t1'] }) });
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    await act(async () => {
      render(
        <QueryClientProvider client={qc}>
          <RouterProvider router={router} />
        </QueryClientProvider>,
      );
    });
    await waitFor(() => expect(screen.getByTestId('tab-raw')).toBeTruthy());
    fireEvent.click(screen.getByTestId('tab-raw'));
    const panel = await screen.findByTestId('panel-raw');
    expect(panel.textContent).not.toContain('THE-END-MARKER');
    const open = screen.getByRole('button', { name: /^Show all/ });
    fireEvent.click(open);
    await waitFor(() => expect(screen.getByTestId('panel-raw').textContent).toContain('THE-END-MARKER'));
  });
});
