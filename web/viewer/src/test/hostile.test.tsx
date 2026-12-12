// Every value of the API goes into the page as TEXT (D-ui-6, as D230 for the viewer before). The whole app runs
// here against a fake API whose every string is HTML or script: names, previews, models, the input and output and
// the error of a span, attribute keys and values, events, scores, session ids, the store's mode. The page must show
// those characters and make no element of them.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { createMemoryHistory, createRouter, RouterProvider } from '@tanstack/react-router';
import { routeTree } from '../router';

const SCRIPT = '<script>alert(1)</script>';
const IMG = '<img src=x onerror=alert(2)>';
const SVG = '<svg onload=alert(3)>';
const LINK = '<a href="javascript:alert(4)">x</a>';
const ALL = [SCRIPT, IMG, SVG, LINK];

const trace = {
  traceId: 't1',
  rootSpanId: 's1',
  startedAt: 1_796_000_000_000,
  endedAt: 1_796_000_009_840,
  name: SCRIPT,
  userId: IMG,
  sessionId: 'sess<b>1</b>',
  spanCount: 2,
  errorCount: 1,
  inputTokens: 100,
  outputTokens: 20,
  costNanos: 41_000_000,
  inputPreview: `user: ${IMG} refund ${SCRIPT}`,
  outputPreview: `assistant: ${SVG}`,
};

const span = {
  traceId: 't1',
  spanId: 's1',
  kind: 'model_generation',
  name: SVG,
  model: LINK,
  startedAt: 1_796_000_000_000,
  endedAt: 1_796_000_009_840,
  status: 'error',
  error: SCRIPT,
  input: `system: ${SCRIPT}\nuser: ${IMG} refund`,
  output: `assistant: ${SVG} refund`,
  inputTokens: 100,
  outputTokens: 20,
  attributes: { [SCRIPT]: IMG, nested: { [SVG]: [LINK] } },
  events: [{ name: SCRIPT, time: 1_796_000_000_500, attributes: { [IMG]: SVG } }],
  service: LINK,
  tags: [SCRIPT],
};

const routes: [RegExp, unknown][] = [
  [/^\/v1\/storage$/, { mode: SCRIPT, spans: 2, traces: 1, diskBytes: 1234 }],
  [/^\/v1\/traces\/find$/, { count: 1, traces: [trace], nextCursor: null }],
  [
    /^\/v1\/traces\/stats$/,
    { count: 1, scanned: 1, complete: true, failed: 1, ended: 1, durationP50Ms: 9840, durationP95Ms: 9840, inputTokens: 100, outputTokens: 20, costNanos: 41_000_000, bucketMs: 1000, from: 1_796_000_000_000, to: 1_796_000_000_001, buckets: [{ at: 1_796_000_000_000, count: 1, failed: 1 }] },
  ],
  [/^\/v1\/aggregate$/, { rows: [{ key: SVG, count: 1, sums: [] }] }],
  [/^\/v1\/search$/, { spans: [{ traceId: 't1', spanId: 's1', startedAt: 1 }], nextCursor: null }],
  [
    /^\/v1\/traces\/t1\/spans\?/,
    {
      count: 2,
      spans: [
        { spanId: 's1', parentSpanId: null, name: SVG, kind: 'model_generation', model: LINK, startedAt: 1_796_000_000_000, endedAt: 1_796_000_009_840, hasError: true, inputTokens: 1, outputTokens: 1 },
        { spanId: 's2', parentSpanId: 's1', name: IMG, kind: 'tool_call', startedAt: 1_796_000_001_000, endedAt: 1_796_000_002_000, hasError: false, inputTokens: 0, outputTokens: 0 },
      ],
      nextCursor: null,
    },
  ],
  [/^\/v1\/traces\/t1\/spans\/s[12]$/, span],
  [/^\/v1\/traces\/t1\/scores$/, { scores: [{ name: SCRIPT, value: 1, label: IMG, comment: SVG, traceId: 't1' }, { name: IMG, value: 0.5, spanId: 's1', traceId: 't1', comment: SCRIPT }] }],
  [/^\/v1\/sessions\/find$/, { count: 1, sessions: [{ sessionId: SCRIPT, userId: IMG, startedAt: 1, endedAt: 2, traceCount: 1, spanCount: 2, errorCount: 1, inputTokens: 1, outputTokens: 1, costNanos: 0, firstInput: SVG, lastOutput: LINK }], nextCursor: null }],
  [/^\/v1\/sessions\/[^/]+\/scores$/, { scores: [{ name: SCRIPT, value: 1, sessionId: 'x', comment: IMG }] }],
  [/^\/v1\/sessions\/[^/]+$/, { session: { sessionId: SCRIPT, userId: IMG, startedAt: 1, endedAt: 2, traceCount: 1, spanCount: 2, errorCount: 1, inputTokens: 1, outputTokens: 1, costNanos: 0 }, traces: [trace] }],
];

/** An answer of `POST /v1/traces/why` whose every text is HTML or script, with right-to-left and very long names. */
const RTL = '\u202Eتم تجاوز الحد';
const LONG = 'x'.repeat(3000);
const whyFact = (part: object, i = 0) => ({ fact: SCRIPT, kind: 'word', parts: [{ kind: 'word', field: 'input', text: IMG, ...part }], a: { with: 12, of: 20 }, b: { with: 0, of: 40 }, allRuns: true, folded: 0, examples: [{ traceId: 't1', spanId: `s${i}` }] });
const whyAnswer = {
  summary: SCRIPT,
  errors: [whyFact({ field: 'error', text: SCRIPT }), whyFact({ kind: 'failedStep', field: 'step', text: SVG })],
  facts: [
    whyFact({ kind: 'phrase', field: 'toolResult', tool: LINK, text: 'x', longer: SCRIPT, words: 3 }),
    whyFact({ kind: 'order', field: 'step', text: IMG, then: SVG }),
    whyFact({ kind: 'value', field: `attributes.${SCRIPT}`, text: LINK }),
    whyFact({ kind: 'order', field: 'step', text: RTL, then: LONG }),
    whyFact({ kind: SCRIPT }), // a kind that the page does not know: the sentence of the engine
  ],
  nothingElse: false,
  notLookedAt: [SCRIPT],
  notes: [IMG],
  compared: 'beforeFailure',
  a: { what: SCRIPT, runs: 20, read: 20, failed: 20, steps: 3 },
  b: { what: IMG, runs: 40, read: 40, failed: 0, steps: 3 },
  sample: SVG,
};
routes.push(
  [/^\/v1\/traces\/why$/, whyAnswer],
  [/^\/v1\/traces\/diff$/, { firstDifference: { a: 0, b: 0, change: 'changed', differs: [IMG, 'output'] }, a: { steps: [{ spanId: SCRIPT, name: SVG }] }, b: { steps: [{ spanId: 's1', name: SCRIPT }] } }],
);

const calls: string[] = [];

beforeEach(() => {
  calls.length = 0;
  vi.stubGlobal('fetch', async (path: string, init?: RequestInit) => {
    calls.push(`${init?.method ?? 'GET'} ${path}`);
    const hit = routes.find(([re]) => re.test(path));
    return new Response(JSON.stringify(hit ? hit[1] : { error: 'no such route in the test' }), { status: hit ? 200 : 404, headers: { 'content-type': 'application/json' } });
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

/** No element came from a value: no script, no img, no svg with onload, no link to javascript:, no on... attribute. */
function noInjectedElement() {
  expect(document.querySelectorAll('script, img, iframe, object, embed')).toHaveLength(0);
  for (const el of document.querySelectorAll('*')) {
    for (const a of el.getAttributeNames()) expect(a.startsWith('on'), `${el.tagName} has ${a}`).toBe(false);
    expect(el.getAttribute('href') ?? '').not.toMatch(/^\s*javascript:/i);
  }
}

describe('every value of the API is text', () => {
  it('in the trace list', async () => {
    await show('/?q=refund');
    await screen.findAllByTestId('trace-row');
    await waitFor(() => expect(document.body.textContent).toContain(SVG)); // the model, from /v1/aggregate
    const text = document.body.textContent ?? '';
    expect(text).toContain(SCRIPT); // the name, and the store's mode
    expect(text).toContain(IMG); // the preview
    expect(screen.getByTestId('trace-name').textContent).toBe(SCRIPT);
    // The search word is marked, and nothing else became an element.
    expect([...document.querySelectorAll('mark')].map((m) => m.textContent)).toEqual(['refund']);
    noInjectedElement();
    // Read-only: no call that writes.
    expect(calls.every((c) => /^GET |^POST \/v1\/(traces\/find|traces\/stats|aggregate|search|sessions\/find)$/.test(c))).toBe(true);
  });

  it('in a trace: the tree, the span, its messages, raw JSON, attributes, events and scores', async () => {
    await show('/trace/t1?q=refund');
    await screen.findByTestId('span-detail');
    const title = await screen.findByTestId('trace-title');
    expect(title.textContent).toBe(SCRIPT);
    expect(screen.getAllByTestId('span-row').map((r) => r.textContent)).toEqual(expect.arrayContaining([expect.stringContaining(SVG), expect.stringContaining(IMG)]));
    expect(screen.getByTestId('span-name').textContent).toBe(SVG);
    const messages = screen.getByTestId('panel-messages').textContent ?? '';
    for (const v of [SCRIPT, IMG, SVG]) expect(messages).toContain(v);
    noInjectedElement();
    for (const tab of ['raw', 'attributes', 'events', 'scores']) {
      fireEvent.click(screen.getByTestId(`tab-${tab}`));
      const panel = await screen.findByTestId(`panel-${tab}`);
      expect(panel.textContent?.length).toBeGreaterThan(0);
      noInjectedElement();
    }
    expect(screen.getByTestId('panel-scores').textContent).toContain(IMG);
    fireEvent.click(screen.getByTestId('tab-attributes'));
    const attrs = (await screen.findByTestId('panel-attributes')).textContent ?? '';
    for (const v of ALL) expect(attrs).toContain(v);
    noInjectedElement();
  });

  it('in "Why did it break?": the facts, the question, the notes, the example runs and the compared run', async () => {
    await show(`/why?q=${encodeURIComponent(SCRIPT)}&service=${encodeURIComponent(IMG)}&open=f0`);
    const words = (await screen.findAllByTestId('why-words')).map((w) => w.textContent);
    expect(words).toEqual([`${LINK} said${SCRIPT}`, `${IMG} ran before ${SVG}`, `${SCRIPT} is ${LINK}`, `${RTL} ran before ${'x'.repeat(80)}…`, SCRIPT, SCRIPT, `${SVG} failed first`]);
    expect(screen.getByTestId('why-filters').textContent).toBe(`${SCRIPT}service ${IMG}`);
    expect([...screen.getByTestId('why-more').querySelectorAll('li')].map((l) => l.textContent)).toEqual([SCRIPT, IMG]);
    // Each name is isolated: a right-to-left one turns no other words around.
    for (const w of screen.getAllByTestId('why-words')) expect(w.querySelectorAll('bdi').length).toBeGreaterThan(0);
    await waitFor(() => expect(screen.getByTestId('why-open').textContent).toBe(SCRIPT)); // the name of the run
    fireEvent.click(screen.getByTestId('why-compare'));
    await waitFor(() => expect(screen.getByTestId('why-compared').textContent).toBe(`First difference: ${SCRIPT}, other ${IMG.slice(0, 20)}…, output.`));
    noInjectedElement();
    expect(calls.every((c) => /^GET |^POST \/v1\/traces\/(find|why|diff)$/.test(c))).toBe(true);
  });

  it('in sessions', async () => {
    await show('/sessions');
    await screen.findAllByTestId('session-row');
    expect(document.body.textContent).toContain(SCRIPT);
    noInjectedElement();
    await show(`/session/${encodeURIComponent(SCRIPT)}`);
    expect((await screen.findAllByTestId('session-title')).at(-1)?.textContent).toBe(SCRIPT);
    noInjectedElement();
  });
});
