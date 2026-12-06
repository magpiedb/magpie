// A row of the trace list shows where its match is (D-ui-11): when the trace's own input and output do not show the
// search, the row shows the first matching step (oldest first) by its name, with the words around the match marked.
// A row whose own text shows the match asks for nothing more.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const trace = { traceId: 't1', rootSpanId: 's1', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, name: 'invoke_agent Support Agent', spanCount: 3, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: 'system: You help shop customers.\nuser: Where is my kettle?', outputPreview: 'It ships in 2 days.' };
const stats = { count: 1, scanned: 1, complete: true, failed: 0, ended: 1, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: 1, outputTokens: 1, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] };
const deep = { traceId: 't1', spanId: 's9', kind: 'processor_run', name: '<img src=x onerror=alert(1)> Guard', startedAt: 1_796_000_000_500, input: 'format: 2\nassistant: modelId: claude-opus-5-5 provider: anthropic', output: '' };

/** Every request: its path and body. */
let sent: { path: string; body: unknown }[] = [];
/** The span the deep request reads (a test may make it long). */
let span: typeof deep = deep;
/** A list request for this word waits until `release`. */
let slowWord = '';
let release: () => void = () => {};

beforeEach(() => {
  sent = [];
  span = deep;
  slowWord = '';
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : null;
    sent.push({ path, body });
    if (slowWord && path === '/v1/traces/find' && JSON.stringify(body).includes(slowWord)) await new Promise<void>((r) => (release = r));
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/storage') return reply({ spans: 3, traces: 1, diskBytes: 1 });
    if (path === '/v1/traces/find') return reply(body?.limit === 0 ? { count: 1, traces: [] } : { count: 1, traces: [trace], nextCursor: null });
    if (path === '/v1/traces/stats') return reply(stats);
    if (path === '/v1/aggregate') return reply({ rows: [] });
    if (path === '/v1/search') return reply({ spans: [{ traceId: 't1', spanId: 's9', startedAt: deep.startedAt }], nextCursor: null });
    if (path === '/v1/traces/t1/spans/s9') return reply(span);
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
  await screen.findByTestId('trace-row');
  return router;
}

const line = () => screen.getByTestId('trace-match');

describe('the first match of a row', () => {
  it('names the deeper step that matches and marks the words there', async () => {
    await show('/?q=claude');
    await waitFor(() => expect(line().textContent).toContain('modelId: claude-opus-5-5'));
    expect(line().textContent?.startsWith('<img src=x onerror=alert(1)> Guard')).toBe(true); // the name, as text
    expect(document.querySelector('[data-testid=trace-match] img')).toBeNull();
    expect([...line().querySelectorAll('mark')].map((m) => m.textContent)).toEqual(['claude']);
    const search = sent.find((r) => r.path === '/v1/search');
    expect(search?.body).toEqual({ filter: { text: { prefix: 'claude' }, traceId: 't1' }, sort: 'oldest', limit: 1 });
  });

  it('keeps the trace text, and asks for nothing more, when that text shows the match', async () => {
    await show('/?q=kettle');
    await waitFor(() => expect(line().textContent).toContain('Where is my kettle?'));
    expect(line().textContent?.startsWith('user')).toBe(true);
    await act(() => new Promise((r) => setTimeout(r, 100)));
    expect(sent.some((r) => r.path === '/v1/search' || r.path.startsWith('/v1/traces/t1/spans/'))).toBe(false);
  });

  it('shows at most about 300 characters of a long line', async () => {
    span = { ...deep, input: 'x '.repeat(50_000) + 'modelId: claude-opus-5-5 ' + 'y '.repeat(50_000) };
    await show('/?q=claude');
    await waitFor(() => expect(line().textContent).toContain('claude-opus-5-5'));
    expect(line().textContent!.length).toBeLessThan(400);
  });

  it('sends no deep request from the rows of the previous search while the new one loads', async () => {
    const router = await show('/?q=kettle');
    await waitFor(() => expect(line().textContent).toContain('kettle'));
    slowWord = 'claude';
    await act(async () => {
      await router.navigate({ to: '/', search: { q: 'claude' } });
    });
    await act(() => new Promise((r) => setTimeout(r, 100)));
    expect(sent.some((r) => r.path === '/v1/search')).toBe(false); // the old row has no mark of `claude`, but waits
    await act(async () => release());
    await waitFor(() => expect(sent.some((r) => r.path === '/v1/search')).toBe(true));
  });
});
