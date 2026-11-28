// npm test: find a span by a word from its input or output, through Mastra's own span query planner.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { SpanType } from '@mastra/core/observability';
import { planSpanQuery } from '@mastra/core/storage';
import type { CreateSpanRecord } from '@mastra/core/storage';
import { afterAll, beforeAll, expect, test } from 'vitest';
import { ObservabilityStorageMagpie, toText } from '../src/index';

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-mastra-search-'));
// No write log and no commit timer: few disk flushes (AGENTS.md rule 2).
const storage = new ObservabilityStorageMagpie({ path: dir, options: { durability: 'none', commitInterval: null } });
afterAll(async () => {
  await storage.close();
  fs.rmSync(dir, { recursive: true, force: true });
});

const t0 = new Date('2026-01-02T12:00:00.000Z');
const span = (spanId: string, extra: Partial<CreateSpanRecord> = {}): CreateSpanRecord => ({
  traceId: 't1',
  spanId,
  parentSpanId: null,
  name: spanId,
  spanType: SpanType.AGENT_RUN,
  isEvent: false,
  startedAt: t0,
  endedAt: new Date(t0.getTime() + 1000),
  ...extra,
});

beforeAll(async () => {
  await storage.batchCreateSpans({
    records: [
      span('agent', {
        input: { messages: [{ role: 'user', content: [{ type: 'text', text: 'Please refund my order 1234' }] }] },
        output: { text: 'I started the refund.' },
      }),
      span('tool', {
        parentSpanId: 'agent',
        spanType: SpanType.TOOL_CALL,
        startedAt: new Date(t0.getTime() + 100),
        input: { orderId: 1234 },
        output: { status: 'refunded' },
      }),
      span('other', { traceId: 't2', startedAt: new Date(t0.getTime() + 200), input: 'hello world', output: 'bye' }),
    ],
  });
});

const query = async (literal: string, field: 'input' | 'output' = 'input') => {
  const plan = planSpanQuery(
    {
      timeRange: { from: t0.toISOString(), to: new Date(t0.getTime() + 60_000).toISOString() },
      where: { op: 'hasAllTokens', left: { path: field }, right: { literal } },
    },
    { allowTokenSearch: true },
  );
  return (await storage.querySpans(plan)).spans;
};

test('finds a span by a word from its input or output', async () => {
  const found = await query('refund');
  expect(found.map(s => s.spanId)).toEqual(['agent']);
  expect(found[0]).toMatchObject({ traceId: 't1', status: 'success', durationMs: 1000 });
  expect(found[0]!.inputPreview).toBe('Please refund my order 1234');

  // Whole words: "refunded" is in the tool output only.
  expect((await query('refunded', 'output')).map(s => s.spanId)).toEqual(['tool']);
  // Every word must occur.
  expect((await query('refund order')).map(s => s.spanId)).toEqual(['agent']);
  expect((await query('refund hello')).map(s => s.spanId)).toEqual([]);
  expect((await query('nowhere')).map(s => s.spanId)).toEqual([]);
  // Words are found inside tool arguments too ("orderId: 1234").
  expect((await query('1234')).map(s => s.spanId).sort()).toEqual(['agent', 'tool']);

  // The full record reads back exactly as written.
  const tool = await storage.getSpan({ traceId: 't1', spanId: 'tool' });
  expect(tool!.span.input).toEqual({ orderId: 1234 });
  expect(tool!.span.output).toEqual({ status: 'refunded' });
});

test('a span written at start and again at end replaces itself', async () => {
  const running = span('long', { traceId: 't3', endedAt: null, input: 'start' });
  await storage.createSpan({ span: running });
  expect((await storage.getRootSpan({ traceId: 't3' }))!.span.endedAt).toBeNull();
  await storage.batchCreateSpans({ records: [{ ...running, endedAt: new Date(t0.getTime() + 5000), output: 'end' }] });
  const trace = await storage.getTrace({ traceId: 't3' });
  expect(trace!.spans).toHaveLength(1);
  expect(trace!.spans[0]).toMatchObject({ output: 'end', endedAt: new Date(t0.getTime() + 5000) });
});

test('readable text of messages', () => {
  expect(toText([{ role: 'user', content: [{ type: 'text', text: 'Hi' }] }, { role: 'assistant', content: 'Yes' }])).toBe(
    'user: Hi\nassistant: Yes',
  );
  expect(toText({ orderId: 1234, nested: { a: 'b' } })).toBe('orderId: 1234\na: b');
  expect(toText('{"role":"user","content":"line\\nbreak"}')).toBe('user: line\nbreak');
});
