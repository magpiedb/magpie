// The side of a search (ANU-162): the list beside the search box sends the words as `text`, `inputText` or
// `outputText`; it is in the URL, makes a step of Back, starts the list again at its first page, goes to the trace,
// and only the text of that side is marked. The fake server holds one span that has the word on both sides.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';
import { TYPE_PAUSE_MS } from '../pages/TracesPage';

const T = 1_796_000_000_000;
const ref = { traceId: 't1', rootSpanId: 's1', startedAt: T, endedAt: T + 1000, name: 'run', spanCount: 1, errorCount: 0, inputTokens: 1, outputTokens: 1, costNanos: 0, inputPreview: 'user: refund in the question', outputPreview: 'refund in the answer' };
const span = { traceId: 't1', spanId: 's1', kind: 'model_generation', name: 'chat', startedAt: T, endedAt: T + 1000, input: 'user: refund in the question, refund', output: 'refund in the answer', attributes: { note: 'refund in an attribute' } };
const stats = { count: 1, scanned: 1, complete: true, failed: 0, ended: 1, durationP50Ms: 1000, durationP95Ms: 1000, inputTokens: 1, outputTokens: 1, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] };

let sent: { path: string; body: any }[] = [];
let listed = ref;

beforeEach(() => {
  sent = [];
  listed = ref;
  localStorage.setItem('magpie.live', 'off');
  Element.prototype.scrollIntoView ??= () => {};
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : null;
    sent.push({ path, body });
    const reply = (v: unknown) => new Response(JSON.stringify(v), { status: 200 });
    if (path === '/v1/storage') return reply({ spans: 1, traces: 1, diskBytes: 1 });
    if (path === '/v1/traces/find') return reply(body.limit === 0 ? { count: 2, traces: [] } : { count: 2, traces: [body.cursor ? { ...listed, traceId: 't2' } : listed], nextCursor: body.cursor ? null : 'page2' });
    if (path === '/v1/traces/stats') return reply(stats);
    if (path === '/v1/aggregate') return reply({ rows: [] });
    if (path === '/v1/search') return reply({ spans: [{ traceId: 't1', spanId: 's1', startedAt: T }], nextCursor: null });
    if (path.startsWith('/v1/traces/t1/spans?')) return reply({ count: 1, spans: [{ ...span, parentSpanId: null, hasError: false }], nextCursor: null });
    if (path === '/v1/traces/t1/spans/s1') return reply(span);
    if (path === '/v1/traces/t1/scores') return reply({ scores: [] });
    return new Response('{}', { status: 404 });
  });
});
afterEach(() => {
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

const side = () => screen.getByRole('combobox', { name: 'Search in' }) as HTMLSelectElement;
const pick = (value: string) => fireEvent.change(side(), { target: { value } });
const box = () => screen.getByTestId('search') as HTMLInputElement;
const lists = () => sent.filter((r) => r.path === '/v1/traces/find' && r.body.limit !== 0);
const lastList = () => lists().at(-1)!.body;
const marked = (el: Element) => [...el.querySelectorAll('mark')].map((m) => m.parentElement!.textContent);
const url = (router: Awaited<ReturnType<typeof show>>) => router.state.location.search;

describe('the side of a search', () => {
  it('is "Both" for a URL with no side, or with one that it does not know', async () => {
    for (const path of ['/?q=refund', '/?q=refund&in=attributes']) {
      await show(path);
      await screen.findByTestId('trace-row');
      expect(side().value).toBe('both');
      expect([...side().options].map((o) => o.text)).toEqual(['Both', 'Input only', 'Output only']);
      expect(lastList().anySpan).toEqual([{ text: { prefix: 'refund' } }]);
      cleanup();
    }
  });

  it('asks again from the first page, keeps the filters, and goes back and forward', async () => {
    const router = await show('/?q=refund%20polic&service=shop&errors=true');
    await screen.findByTestId('trace-row');
    fireEvent.click(screen.getByRole('button', { name: /^Load/ }));
    await waitFor(() => expect(lastList().cursor).toBe('page2'));
    pick('input');
    const both = { and: [{ text: { words: 'refund' } }, { text: { prefix: 'polic' } }] };
    const input = { and: [{ inputText: { words: 'refund' } }, { inputText: { prefix: 'polic' } }] };
    const output = { and: [{ outputText: { words: 'refund' } }, { outputText: { prefix: 'polic' } }] };
    await waitFor(() => expect(lastList().anySpan).toEqual([input]));
    expect(lastList().cursor).toBeNull();
    expect(lastList().filter).toEqual({ hasError: true, service: 'shop' });
    await waitFor(() => expect(screen.getAllByTestId('trace-row')).toHaveLength(1));
    await waitFor(() => expect(sent.filter((r) => r.path === '/v1/traces/stats').at(-1)!.body.query.anySpan).toEqual([input])); // the strip too
    expect(url(router)).toEqual({ q: 'refund polic', in: 'input', service: 'shop', errors: true });
    pick('output');
    await waitFor(() => expect(lastList().anySpan).toEqual([output]));
    await act(async () => router.history.back());
    await waitFor(() => expect(side().value).toBe('input'));
    await act(async () => router.history.back());
    await waitFor(() => expect(side().value).toBe('both'));
    expect(box().value).toBe('refund polic');
    expect(lists().some((l) => JSON.stringify(l.body.anySpan) === JSON.stringify([both]))).toBe(true);
    await act(async () => router.history.forward());
    await waitFor(() => expect(side().value).toBe('input'));
    pick('both');
    await waitFor(() => expect(url(router)).toEqual({ q: 'refund polic', service: 'shop', errors: true }));
  });

  it('takes the words that wait for the pause with it, in one search', async () => {
    const router = await show('/');
    await screen.findByTestId('trace-row');
    fireEvent.change(box(), { target: { value: 'refund' } });
    pick('output');
    await waitFor(() => expect(url(router)).toEqual({ q: 'refund', in: 'output' }));
    const n = lists().length;
    await act(() => new Promise((r) => setTimeout(r, TYPE_PAUSE_MS * 2)));
    expect(lists().length).toBe(n);
    // The next words stay on the side, and are a step of their own.
    fireEvent.change(box(), { target: { value: 'refund policy' } });
    await waitFor(() => expect(url(router)).toEqual({ q: 'refund policy', in: 'output' }));
    // Back to the step before drops what waits, also when only the side differs.
    await act(async () => router.history.back());
    await waitFor(() => expect(url(router)).toEqual({ q: 'refund', in: 'output' }));
  });

  it('drops the waiting words when Back changes only the side', async () => {
    const router = await show('/?q=refund');
    await screen.findByTestId('trace-row');
    pick('input');
    await waitFor(() => expect(url(router)).toEqual({ q: 'refund', in: 'input' }));
    fireEvent.change(box(), { target: { value: 'refund policy' } });
    await act(async () => router.history.back());
    await act(() => new Promise((r) => setTimeout(r, TYPE_PAUSE_MS * 2)));
    expect(url(router)).toEqual({ q: 'refund' });
    expect(box().value).toBe('refund');
  });
});

describe('the marks of a side', () => {
  it('marks the first match of a row on that side, and asks for a deeper step on that side', async () => {
    await show('/?q=refund&in=output');
    const line = await screen.findByTestId('trace-match');
    expect(line.textContent).toContain('refund in the answer');
    expect(screen.getByTestId('trace-row').getAttribute('href')).toBe('/trace/t1?q=refund&in=output');
    expect(sent.some((r) => r.path === '/v1/search')).toBe(false);
    cleanup();
    // The word is in the shown input only: a search on the output must look for the step, and never mark the input.
    listed = { ...ref, outputPreview: 'no such word' };
    await show('/?q=refund&in=output');
    await waitFor(() => expect(screen.getByTestId('trace-match').textContent).toContain('refund in the answer'));
    expect(sent.find((r) => r.path === '/v1/search')!.body).toEqual({ filter: { outputText: { prefix: 'refund' }, traceId: 't1' }, sort: 'oldest', limit: 1 });
  });

  it.each([
    ['', 'text', 3],
    ['&in=input', 'inputText', 2],
    ['&in=output', 'outputText', 1],
  ])('marks the messages of a trace with %j and shows both texts', async (param, field, count) => {
    await show(`/trace/t1?q=refund${param}`);
    const panel = await screen.findByTestId('panel-messages');
    const link = screen.getByRole('link', { name: 'Open in new tab' });
    const fields = new URLSearchParams(link.getAttribute('href')!.split('?')[1]);
    expect(fields.get('q')).toBe('refund');
    expect(fields.get('in')).toBe(new URLSearchParams(param).get('in'));
    expect(sent.find((r) => r.path === '/v1/search')!.body.filter).toEqual({ [field]: { prefix: 'refund' }, traceId: 't1' });
    expect(panel.textContent).toContain('refund in the question');
    expect(panel.textContent).toContain('refund in the answer');
    expect(panel.querySelectorAll('mark')).toHaveLength(count);
    for (const t of marked(panel)) if (param) expect(t).toContain(param.endsWith('input') ? 'question' : 'answer');
    expect(screen.getByTestId('find-count').textContent).toBe(`1 of ${count}`);
    await waitFor(() => expect(screen.getByTestId('span-hits').textContent).toBe(String(count)));
  });

  it('marks only its value in the raw JSON and no attribute, until the side is taken off', async () => {
    await show('/trace/t1?q=refund&in=output');
    await screen.findByTestId('panel-messages');
    fireEvent.click(screen.getByTestId('tab-raw'));
    const raw = screen.getByTestId('panel-raw');
    expect(raw.querySelectorAll('mark')).toHaveLength(1);
    expect(raw.querySelector('mark')!.previousSibling!.textContent!.endsWith('"output": "')).toBe(true);
    fireEvent.click(screen.getByTestId('tab-attributes'));
    expect(screen.getByTestId('panel-attributes').querySelector('mark')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Only the output. Find in the whole span' }));
    expect(within(screen.getByTestId('panel-attributes')).getByText('refund').tagName).toBe('MARK');
    expect(screen.queryByTestId('find-side')).toBeNull();
  });
});
