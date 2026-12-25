// A connection that drops in the middle of an answer: the status was 200, but the body never ends and `json()`
// fails. That is a failed request (tried again, then a clear line on the page), never an answer: as an answer,
// `null` broke the page and "Something went wrong!" stayed until a reload.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { api, ApiError, retry } from '../lib/api';
import { routeTree } from '../router';

const trace = { traceId: 't1', rootSpanId: 's1', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, name: 'refund-run', spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: 'user: my refund', outputPreview: '' };
const span = { traceId: 't1', spanId: 's1', parentSpanId: null, name: 'answer', kind: 'model_generation', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, hasError: false, inputTokens: 1, outputTokens: 1 };
const session = { sessionId: 'c1', userId: 'u', startedAt: 1, endedAt: 2, traceCount: 1, spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0 };
const stats = { count: 1, scanned: 1, complete: true, failed: 0, ended: 1, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: 1, outputTokens: 1, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] };
const answers: [RegExp, unknown][] = [
  [/^\/v1\/storage$/, { spans: 1, traces: 1, diskBytes: 1 }],
  [/^\/v1\/traces\/find$/, { count: 1, traces: [trace], nextCursor: null }],
  [/^\/v1\/traces\/stats$/, stats],
  [/^\/v1\/traces\/t1\/spans\?/, { count: 1, spans: [span], nextCursor: null }],
  [/^\/v1\/traces\/t1\/spans\/s1$/, span],
  [/^\/v1\/traces\/t1\/scores$/, { scores: [] }],
  [/^\/v1\/sessions\/find$/, { count: 1, sessions: [session], nextCursor: null }],
  [/^\/v1\/aggregate$/, { rows: [] }],
];

/** How many of the next answers are cut. */
let cuts = 0;

/** 200 and its headers came, then half of the body, then the connection dropped. */
const cutAnswer = (text: string) => {
  const half = new TextEncoder().encode(text.slice(0, text.length / 2));
  let sent = false;
  const body = new ReadableStream({
    pull(c) {
      if (sent) return c.error(new TypeError('network error'));
      sent = true;
      c.enqueue(half);
    },
  });
  return new Response(body, { status: 200 });
};

beforeEach(() => {
  cuts = 0;
  vi.stubGlobal('fetch', async (path: string) => {
    const text = JSON.stringify(answers.find(([re]) => re.test(path))?.[1] ?? {});
    if (cuts > 0) {
      cuts -= 1;
      return cutAnswer(text);
    }
    return new Response(text, { status: 200 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** The app with its own rule for a retry (main.tsx), without the wait before it. */
async function show(path: string) {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry, retryDelay: 0 } } });
  await act(async () => {
    render(
      <QueryClientProvider client={qc}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  return qc;
}

const broken = () => expect(document.body.textContent).not.toContain('Something went wrong');

describe('an answer that is cut', () => {
  it('is an error, not the answer null', async () => {
    cuts = 1;
    await expect(api('/v1/storage')).rejects.toThrow('The connection to the server dropped before the answer ended.');
  });

  it('of an error status keeps its status', async () => {
    vi.stubGlobal('fetch', async () => new Response('<html>', { status: 502, statusText: 'Bad Gateway' }));
    const error = await api('/v1/storage').catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ApiError);
    expect((error as ApiError).message).toBe('502 Bad Gateway');
  });

  it.each([
    ['the list', '/', 'refund-run'],
    ['a trace', '/trace/t1', 'refund-run'],
    ['the sessions', '/sessions', '1 session, newest first'],
  ])('at the first load of %s is asked again', async (_, path, text) => {
    cuts = 2;
    await show(path);
    await waitFor(() => expect(document.body.textContent).toContain(text));
    broken();
  });

  it('at a refresh of the list leaves the rows, and a longer cut says why until the next refresh', async () => {
    const qc = await show('/');
    await waitFor(() => expect(document.body.textContent).toContain('refund-run'));
    const refresh = () => act(() => qc.refetchQueries({ queryKey: ['traces'] }));

    cuts = 1;
    await refresh();
    broken();
    expect(document.body.textContent).toContain('refund-run');

    cuts = 3; // the first try and both retries
    await refresh();
    broken();
    await waitFor(() => expect(screen.getByRole('alert').textContent).toBe('The connection to the server dropped before the answer ended.'));

    await refresh();
    await waitFor(() => expect(document.body.textContent).toContain('refund-run'));
    expect(screen.queryByRole('alert')).toBeNull();
  });
});
