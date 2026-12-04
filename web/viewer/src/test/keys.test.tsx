// The API key flow (`--auth keys`): the dialog asks for a key on a 401, says when the server did not take a key, and
// takes the right one. jsdom has no <dialog> methods: the stand-in below behaves as the HTML spec says, with the
// `close` event of close() queued as a task (it arrives after the code that called close() goes on).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const proto = ((window as unknown as { HTMLDialogElement?: { prototype: object } }).HTMLDialogElement ?? HTMLElement).prototype as Record<string, unknown>;
if (typeof proto.showModal !== 'function') {
  if (!('open' in proto)) Object.defineProperty(proto, 'open', { configurable: true, get(this: HTMLElement) { return this.hasAttribute('open'); } });
  proto.showModal = function (this: HTMLElement) {
    this.setAttribute('open', '');
  };
  proto.close = function (this: HTMLElement) {
    if (!this.hasAttribute('open')) return;
    this.removeAttribute('open');
    setTimeout(() => this.dispatchEvent(new Event('close')));
  };
}

export const KEY = 'mgp_' + 'a'.repeat(64);
const trace = { traceId: 't1', rootSpanId: 's1', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, name: 'secret-trace-name', spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0 };
const span = { traceId: 't1', spanId: 's1', kind: 'agent_run', name: 'secret-span-name', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, input: 'secret input' };
const answers: [RegExp, unknown][] = [
  [/^\/v1\/storage$/, { spans: 1, traces: 1, diskBytes: 1 }],
  [/^\/v1\/traces\/find$/, { count: 1, traces: [trace], nextCursor: null }],
  [/^\/v1\/traces\/stats$/, { count: 1, scanned: 1, complete: true, failed: 0, ended: 1, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: 1, outputTokens: 1, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] }],
  [/^\/v1\/aggregate$/, { rows: [] }],
  [/^\/v1\/traces\/t1\/spans\?/, { count: 1, spans: [{ spanId: 's1', parentSpanId: null, name: 'secret-span-name', kind: 'agent_run', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, hasError: false, inputTokens: 0, outputTokens: 0 }], nextCursor: null }],
  [/^\/v1\/traces\/t1\/spans\/s1$/, span],
  [/^\/v1\/traces\/t1\/scores$/, { scores: [] }],
];
export const sent: { path: string; auth: string | null }[] = [];

beforeEach(() => {
  sent.length = 0;
  sessionStorage.clear();
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const auth = (init?.headers as Record<string, string> | undefined)?.authorization ?? null;
    sent.push({ path, auth });
    if (auth !== `Bearer ${KEY}`) return new Response(JSON.stringify({ error: 'API key needed' }), { status: 401 });
    const hit = answers.find(([re]) => re.test(path));
    return new Response(JSON.stringify(hit ? hit[1] : { error: 'not in the test' }), { status: hit ? 200 : 404 });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

export async function show(path: string) {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await act(async () => {
    render(
      <QueryClientProvider client={qc}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
}

const dialog = () => document.querySelector('dialog')!;
const giveKey = (key: string) => {
  fireEvent.change(screen.getByTestId('key-input'), { target: { value: key } });
  fireEvent.submit(screen.getByTestId('key-input').closest('form')!);
};
const settle = () => act(() => new Promise((r) => setTimeout(r, 30)));

describe('the API key', () => {
  it('Forget key clears every answer that came with the key, and asks for a key (review of 4159e69, item 2)', async () => {
    await show('/trace/t1');
    await waitFor(() => expect(dialog().hasAttribute('open')).toBe(true));
    giveKey(KEY);
    await waitFor(() => expect(screen.getByTestId('span-name').textContent).toBe('secret-span-name'));
    await settle();
    expect(screen.getByTestId('trace-title').textContent).toBe('secret-trace-name');
    const before = sent.length;
    fireEvent.click(screen.getByRole('button', { name: 'Forget key' }));
    await settle();
    const body = document.body.textContent ?? '';
    expect(body).not.toContain('secret-trace-name');
    expect(body).not.toContain('secret-span-name');
    expect(body).not.toContain('secret input');
    expect(sessionStorage.getItem('magpie.apiKey')).toBeNull();
    expect(dialog().hasAttribute('open')).toBe(true);
    expect(sent.slice(before).every((r) => r.auth === null)).toBe(true);
    // The key again: the page comes back with it.
    giveKey(KEY);
    await waitFor(() => expect(screen.getByTestId('trace-title').textContent).toBe('secret-trace-name'));
    expect(sent.at(-1)?.auth).toBe(`Bearer ${KEY}`);
  });


  it('a refused key opens the prompt again, with the reason, and it stays open', async () => {
    await show('/');
    await waitFor(() => expect(dialog().hasAttribute('open')).toBe(true));
    giveKey('mgp_wrong');
    await waitFor(() => expect(screen.getByText('The server did not take this key.')).toBeTruthy());
    await settle(); // the close event of the first close() comes now: it must not close the prompt again
    expect(dialog().hasAttribute('open')).toBe(true);
    giveKey(KEY);
    await waitFor(() => expect(screen.getAllByTestId('trace-name')[0].textContent).toBe('secret-trace-name'));
    await settle();
    expect(dialog().hasAttribute('open')).toBe(false);
  });
});
