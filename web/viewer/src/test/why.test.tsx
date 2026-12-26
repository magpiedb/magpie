// The page "Why did it break?" (ANU-135) in the whole app against a fake API: the way to it, one question and no
// second one, the request that stops when the user leaves, each state in plain words, the example runs.
// The answer is src/test/why-answer.json (made-up runs of a support agent, the shape of crates/core/src/why.rs).
// why-real-answer.json is the answer of the real route to the made-up runs of scripts/why-example.py.
// The same page against the real route: crates/server/e2e/viewer.mjs, `whyReal`.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { retry } from '../lib/api';
import { routeTree } from '../router';
import answer from './why-answer.json';
import real from './why-real-answer.json';

type Reply = { status?: number; body: unknown } | 'never';
interface Call {
  path: string;
  body: Record<string, any>;
  signal?: AbortSignal | null;
}

const run = (id: string, failed: boolean) => ({ traceId: id, rootSpanId: 'root', startedAt: 1_796_000_000_000, endedAt: 1_796_000_003_000, name: 'invoke_agent support', spanCount: 3, errorCount: failed ? 1 : 0, inputTokens: 1, outputTokens: 1, costNanos: 0 });
const span = (id: string) => ({ spanId: id, parentSpanId: null, name: `step ${id}`, kind: 'tool_call', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, hasError: true, inputTokens: 0, outputTokens: 0 });

let calls: Call[] = [];
let why: () => Reply = () => ({ body: answer });
let failedRuns = 3;
let complete = true;
let sameName = 12;

/** The answer of the diff of two runs that do not differ; null: the runs of the other tests. */
let sameSteps: object | null = null;

beforeEach(() => {
  sameSteps = null;
  calls = [];
  why = () => ({ body: answer });
  failedRuns = 3;
  complete = true;
  sameName = 12;
  vi.stubGlobal('fetch', (path: string, init?: RequestInit) => {
    const body = init?.body ? JSON.parse(String(init.body)) : {};
    calls.push({ path, body, signal: init?.signal });
    const reply = (v: unknown, status = 200) => Promise.resolve(new Response(JSON.stringify(v), { status }));
    if (path === '/v1/traces/why') {
      const r = why();
      if (r === 'never') return new Promise((_, no) => init?.signal?.addEventListener('abort', () => no(new DOMException('stopped', 'AbortError'))));
      return reply(r.body, r.status);
    }
    if (path === '/v1/storage') return reply({ spans: 1, traces: 1, diskBytes: 1 });
    if (path === '/v1/traces/stats') return reply({ count: 9, scanned: 9, complete, failed: failedRuns, ended: 9, durationP50Ms: 1, durationP95Ms: 1, inputTokens: 1, outputTokens: 1, costNanos: 0, bucketMs: null, from: null, to: null, buckets: [] });
    if (path === '/v1/traces/diff' && sameSteps) return reply(sameSteps);
    if (path === '/v1/traces/diff')
      return reply({ firstDifference: { a: 0, b: 1, change: 'changed', differs: ['output', 'error'] }, a: { steps: [{ spanId: 'good-step', name: 'lookup_order' }] }, b: { steps: [{ spanId: 'x', name: 'x' }, { spanId: 'bad-step', name: 'lookup_order' }] } });
    if (path === '/v1/traces/find') {
      const f = body.filter ?? {};
      if (body.limit === 0) return reply({ count: f.name ? sameName : 9, traces: [] });
      if (f.hasError === false) return reply({ count: 1, traces: [run('good-run', false)] });
      return reply({ count: 1, traces: [run(f.traceId ?? 'list-run', true)], nextCursor: null });
    }
    if (/\/spans\?/.test(path)) return reply({ count: 1, spans: [span('why-step-1b')], nextCursor: null });
    if (/\/spans\//.test(path)) return reply({ traceId: 'why-run-1', ...span('why-step-1b'), input: '{}', output: 'sorry: rate limit exceeded, wait' });
    if (/\/scores$/.test(path)) return reply({ scores: [] });
    return reply({ rows: [], spans: [] });
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

async function show(path: string) {
  const router = createRouter({ routeTree, history: createMemoryHistory({ initialEntries: [path] }) });
  const qc = new QueryClient({ defaultOptions: { queries: { retry, retryDelay: 1 } } }); // the app's own retry rule
  await act(async () => {
    render(
      <QueryClientProvider client={qc}>
        <RouterProvider router={router} />
      </QueryClientProvider>,
    );
  });
  return router;
}

const questions = () => calls.filter((c) => c.path === '/v1/traces/why');
const page = () => document.querySelector('main')?.textContent ?? '';
const pause = (ms = 60) => act(() => new Promise((r) => setTimeout(r, ms)));

describe('the way to the page', () => {
  it('is a button on the trace list, with the search and the time range in the URL', async () => {
    const router = await show('/?q=refund&range=24h&service=support&errors=true');
    const button = await screen.findByTestId('why');
    expect(button.textContent).toBe('Why did it break?');
    fireEvent.click(button);
    await screen.findByTestId('why-facts');
    expect(router.state.location.pathname).toBe('/why');
    expect(router.state.location.search).toEqual({ q: 'refund', range: '24h', service: 'support' });
    const { a, b, compare } = questions()[0].body;
    expect(a.filter).toMatchObject({ service: 'support', hasError: true });
    expect(b).toEqual({ ...a, filter: { ...a.filter, hasError: false } });
    expect(compare).toBe('beforeFailure');
    expect(screen.getByTestId('why-filters').textContent).toBe('refundservice support');
    expect(screen.getByRole('link', { name: 'Traces' }).getAttribute('aria-current')).toBe('page');
    // Back gives the list again, with its search.
    await act(async () => router.history.back());
    await screen.findByTestId('search');
    expect(router.state.location.search).toMatchObject({ q: 'refund', errors: true });
  });

  it('is not there with no failed run, or for one run', async () => {
    failedRuns = 0;
    await show('/?range=24h');
    await screen.findByTestId('summary-title');
    expect(screen.queryByTestId('why')).toBeNull();
    cleanup();
    failedRuns = 1;
    await show('/?trace=abc');
    await screen.findByTestId('summary-title');
    expect(screen.queryByTestId('why')).toBeNull();
  });

  it('is there when older runs, that the strip did not read, can have failed', async () => {
    failedRuns = 0;
    complete = false;
    await show('/');
    expect(await screen.findByTestId('why')).toBeTruthy();
  });

  it('is a link on a failed trace when enough runs with its name failed', async () => {
    const router = await show('/trace/why-run-1');
    fireEvent.click(await screen.findByTestId('why-like-this'));
    await screen.findByTestId('why-facts');
    expect(router.state.location.search).toEqual({ name: 'invoke_agent support' });
    expect(questions()[0].body.a.filter).toEqual({ name: 'invoke_agent support', hasError: true });
    cleanup();
    sameName = 9;
    await show('/trace/why-run-1');
    await screen.findByTestId('trace-title');
    await pause();
    expect(screen.queryByTestId('why-like-this')).toBeNull();
  });
});

describe('the answer', () => {
  it('shows the facts, the errors and the counts as text', async () => {
    await show('/why?range=24h');
    const facts = within(await screen.findByTestId('why-facts')).getAllByTestId('why-fact');
    expect(screen.getByTestId('why-title').textContent).toBe('638 failed runs against 17,764 good ones, last 24 hours');
    expect(facts.map((f) => within(f).getByTestId('why-words').textContent)).toEqual(['search_orders saidrate limit exceeded', 'send_refund ran before check_policy', 'An input hasgift card']);
    expect(within(facts[0]).getByTestId('bar-failed').textContent).toBe('failed runs: 65%412 of 638');
    expect(within(facts[0]).getByTestId('bar-good').textContent).toBe('good runs: 0.2%31 of 17,764');
    const errors = within(screen.getByTestId('why-errors')).getAllByTestId('why-error');
    expect(errors.map((e) => within(e).getByTestId('why-words').textContent)).toEqual(['order not found', 'deadline exceeded']);
    expect(within(errors[0]).queryByTestId('bar-good')).toBeNull();
    expect(screen.getAllByRole('heading').map((h) => h.textContent)).toEqual(expect.arrayContaining(['Why did it break?', 'Before the failure', 'How they fail']));
    expect(screen.getByTestId('why-foot').textContent).toBe('Nothing else separates these runs.This shows what goes together, not a proof.');
  });

  it('shows an answer of the real route: the words of one line, the error and the step that failed', async () => {
    why = () => ({ body: real });
    await show('/why?range=24h');
    const fact = await screen.findByTestId('why-fact');
    expect(screen.getByTestId('why-title').textContent).toBe('150 failed runs against 450 good ones, last 24 hours');
    expect(within(fact).getByTestId('why-words').textContent).toBe('lookup_order saidpaid_with: gift card');
    expect(within(fact).getByTestId('bar-failed').textContent).toBe('failed runs: 75%113 of 150');
    expect(within(fact).getByTestId('bar-good').textContent).toBe('good runs: 1.6%7 of 450');
    const error = screen.getByTestId('why-error');
    expect(within(error).getByTestId('why-words').textContent).toBe('refund refused: no card on this payment');
    expect(within(error).getByTestId('why-step').textContent).toBe('issue_refund failed first');
    expect(within(error).getByTestId('why-show').getAttribute('aria-label')).toBe('Show 2 example runs: refund refused: no card on this payment, issue_refund failed first');
    expect(screen.getByTestId('why-more').querySelector('summary')?.textContent).toBe('1 thing not looked at');
    expect(page()).not.toContain('Nothing else');
  });

  it('says "nothing else" only when the answer says it, and what was not read', async () => {
    why = () => ({ body: { ...answer, nothingElse: false, b: { ...answer.b, read: 2000 }, notLookedAt: ['A sample was read, not every run. Counted on ...', 'The time limit ended.'], notes: ['The runs of A are longer.'] } });
    await show('/why');
    const foot = await screen.findByTestId('why-foot');
    expect(foot.textContent).not.toContain('Nothing else');
    expect(foot.textContent).toContain('This shows what goes together, not a proof.');
    expect(screen.getByTestId('why-sample').textContent).toBe('Read 2,000 of 17,764 good runs.');
    const more = screen.getByTestId('why-more');
    expect(more.querySelector('summary')?.textContent).toBe('1 thing not looked at, 1 note');
    expect([...more.querySelectorAll('li')].map((l) => l.textContent)).toEqual(['A: the failed runs. B: the good runs.', 'The time limit ended.', 'The runs of A are longer.']);
  });

  it('shows five facts first, and all 20 with no second question', async () => {
    why = () => ({ body: { ...answer, facts: Array.from({ length: 20 }, (_, i) => ({ ...answer.facts[i % 3], inside: i === 19 ? 0 : undefined })) } });
    await show('/why');
    await screen.findByTestId('why-facts');
    expect(screen.getAllByTestId('why-fact')).toHaveLength(5);
    expect(screen.getAllByTestId('why-fact')[1].textContent).toContain('in some of the runs above');
    expect(page()).not.toContain('Nothing else');
    fireEvent.click(screen.getByRole('button', { name: 'Show 15 more' }));
    expect(screen.getAllByTestId('why-fact')).toHaveLength(20);
    expect(page()).toContain('Nothing else separates these runs.');
    expect(questions()).toHaveLength(1);
  });

  it.each([
    ['no failed run', { a: { ...answer.a, runs: 0, read: 0 } }, 'No failed runs here.'],
    ['no good run', { b: { ...answer.b, runs: 0, read: 0 } }, 'No good runs here to compare with.'],
    ['few runs', { a: { ...answer.a, runs: 4, read: 4 } }, 'Only 4 failed runs. It takes about 10 to tell.'],
    ['nothing found', {}, 'Nothing before the failure separates these runs from the good ones.'],
  ])('has one line for %s', async (_, change, text) => {
    why = () => ({ body: { ...answer, facts: [], errors: [], ...change } });
    await show('/why');
    expect((await screen.findByTestId('why-empty')).textContent).toBe(text);
    expect(page()).not.toContain('Nothing else separates');
    expect(page()).not.toContain('How they fail');
  });
});

describe('the example runs', () => {
  it('open at the step that has the fact, with its words marked; Back asks nothing again', async () => {
    const router = await show('/why?range=24h');
    const button = (await screen.findAllByTestId('why-show'))[0];
    expect(button.getAttribute('aria-label')).toBe('Show 2 example runs: search_orders said rate limit exceeded');
    expect(button.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(button);
    const links = await screen.findAllByTestId('why-open');
    expect(links).toHaveLength(2);
    await waitFor(() => expect(links[0].textContent).toBe('invoke_agent support'));
    expect(screen.getAllByTestId('why-show')[0].getAttribute('aria-expanded')).toBe('true');
    expect(router.state.location.search).toEqual({ range: '24h', open: 'f0' });
    fireEvent.click(links[0]);
    await screen.findByTestId('span-detail');
    expect(router.state.location.pathname).toBe('/trace/why-run-1');
    expect(router.state.location.search).toEqual({ span: 'why-step-1b', q: '"rate limit exceeded"' });
    await waitFor(() => expect([...document.querySelectorAll('[data-testid=span-detail] mark')].map((m) => m.textContent)).toEqual(['rate limit exceeded']));
    await act(async () => router.history.back());
    expect(await screen.findAllByTestId('why-example')).toHaveLength(2); // still open
    expect(questions()).toHaveLength(1);
  });

  it('compare with the last good run before them: the first step that differs, a link to it in both', async () => {
    await show('/why?service=support&open=f0');
    fireEvent.click((await screen.findAllByTestId('why-compare'))[0]);
    await waitFor(() => expect(screen.getByTestId('why-compared').textContent).toBe('First difference: lookup_order, other output, error.'));
    const good = calls.find((c) => c.path === '/v1/traces/find' && c.body.filter?.hasError === false)!;
    expect(good.body.filter).toEqual({ service: 'support', hasError: false, name: 'invoke_agent support', to: 1_796_000_000_000 });
    expect(calls.find((c) => c.path === '/v1/traces/diff')!.body).toMatchObject({ a: 'good-run', b: 'why-run-1' });
    expect(screen.getByTestId('why-good-run').getAttribute('href')).toContain('/trace/good-run?span=good-step');
    expect(screen.getByRole('link', { name: 'Failed run' }).getAttribute('href')).toContain('/trace/why-run-1?span=bad-step');
  });

  it('says that the runs did the same steps only when every step was compared', async () => {
    const steps = [{ spanId: 'x', name: 'x' }];
    for (const [cutA, cutB, want] of [
      [false, false, 'Both runs did the same steps.'],
      [true, false, 'No difference found, but a run was too long: only its first steps were compared.'],
      [false, true, 'No difference found, but a run was too long: only its first steps were compared.'],
    ] as const) {
      sameSteps = { firstDifference: null, a: { steps, truncated: cutA }, b: { steps, truncated: cutB } };
      await show('/why?service=support&open=f0');
      fireEvent.click((await screen.findAllByTestId('why-compare'))[0]);
      await waitFor(() => expect(screen.getByTestId('why-compared').textContent).toBe(want));
      cleanup();
    }
  });
});

describe('a question that takes long, or fails', () => {
  it('says what is compared, and stops when the user leaves', async () => {
    why = () => 'never';
    const router = await show('/why?range=24h');
    await waitFor(() => expect(screen.getByTestId('why-title').textContent).toBe('Comparing the failed runs with the good ones, last 24 hours…'));
    expect(document.querySelector('main')?.getAttribute('aria-busy')).toBe('true');
    expect(screen.getByTestId('why-waiting').getAttribute('aria-hidden')).toBe('true');
    expect(questions()[0].signal?.aborted).toBe(false);
    await act(async () => router.navigate({ to: '/' }));
    await pause();
    expect(questions()).toHaveLength(1);
    expect(questions()[0].signal?.aborted).toBe(true);
  });

  it('a busy server: says so, asks again only when the user says it', async () => {
    why = () => ({ status: 429, body: { error: 'BUSY: one question of this kind runs and 3 wait; ask again in a few seconds' } });
    await show('/why');
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('Another question is running. Try again in a few seconds.');
    await pause();
    expect(questions()).toHaveLength(1);
    why = () => ({ body: answer });
    fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }));
    await screen.findByTestId('why-facts');
    expect(questions()).toHaveLength(2);
    expect(screen.queryByRole('alert')).toBeNull();
  });

  // magpie-server before this route reads `why` as a trace id, and that path takes only GET: 405 with no body.
  it.each([404, 405])('an older server (%i): plain words and no Retry', async (status) => {
    why = () => ({ status, body: null });
    await show('/why');
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toBe('This server cannot answer this yet. It needs a newer magpie-server.');
    expect(questions()).toHaveLength(1);
  });
});
