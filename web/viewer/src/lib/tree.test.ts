import { describe, expect, it } from 'vitest';
import { bar, extent, spanTree, tickLabel, ticks } from './tree';
import type { TraceSpan } from './types';

const span = (spanId: string, parentSpanId: string | null, startedAt: number, endedAt: number | null = startedAt + 10, extra: Partial<TraceSpan> = {}): TraceSpan => ({
  spanId,
  parentSpanId,
  name: spanId,
  kind: 'tool_call',
  startedAt,
  endedAt,
  hasError: false,
  inputTokens: 0,
  outputTokens: 0,
  ...extra,
});

describe('the span tree', () => {
  it('puts children under their parent, oldest first, with their depth', () => {
    const rows = spanTree([span('c2', 'r', 30), span('r', null, 0, 100), span('c1', 'r', 10), span('g', 'c1', 12)]);
    expect(rows.map((r) => `${r.span.spanId}:${r.depth}`)).toEqual(['r:0', 'c1:1', 'g:2', 'c2:1']);
  });
  it('shows a span whose parent is not in the list as a root', () => {
    const rows = spanTree([span('a', 'missing', 5), span('b', null, 0)]);
    expect(rows.map((r) => `${r.span.spanId}:${r.depth}`)).toEqual(['b:0', 'a:0']);
  });
  it('shows each span of a cycle of parents once and never loops', () => {
    const rows = spanTree([span('a', 'b', 0), span('b', 'a', 1), span('c', 'c', 2)]);
    expect(rows.map((r) => r.span.spanId).sort()).toEqual(['a', 'b', 'c']);
  });
  it('takes a chain of 100,000 spans (no recursion)', () => {
    const spans = Array.from({ length: 100_000 }, (_, i) => span(`s${i}`, i ? `s${i - 1}` : null, i));
    const rows = spanTree(spans);
    expect(rows).toHaveLength(100_000);
    expect(rows[99_999].depth).toBe(99_999);
  });
});

describe('the timeline', () => {
  it('places a bar by its start and end on the axis', () => {
    expect(bar(span('a', null, 250, 750), 0, 1000, 1000, 100)).toEqual({ left: 25, width: 50 });
    expect(bar(span('a', null, 0, 1000), 0, 1000, 2000, 280)).toEqual({ left: 0, width: 140 });
  });
  it('runs a span with no end to the end of the trace, and stays in the axis', () => {
    expect(bar(span('a', null, 500, null), 0, 1000, 1000, 100)).toEqual({ left: 50, width: 50 });
    expect(bar(span('a', null, -50, 5000), 0, 1000, 1000, 100)).toEqual({ left: 0, width: 100 });
  });
  it('knows the extent of a trace', () => {
    expect(extent([span('a', null, 100, 300), span('b', null, 50, 120), span('c', null, 200, null)])).toEqual({ t0: 50, t1: 300 });
    expect(extent([])).toEqual({ t0: 0, t1: 0 });
  });
  it('cuts the axis in 4 round steps that cover the trace', () => {
    expect(ticks(9840).ticks).toEqual([0, 2500, 5000, 7500, 10000]);
    expect(ticks(2400)).toEqual({ ticks: [0, 600, 1200, 1800, 2400], scale: 2400 });
    for (const total of [1, 7, 999, 1234, 98_765, 3_600_000]) {
      const t = ticks(total);
      expect(t.scale).toBeGreaterThanOrEqual(total);
      expect(t.scale).toBeLessThan(total * 1.6 + 4);
    }
    expect([0, 600, 2500, 90_000, 7_200_000].map(tickLabel)).toEqual(['0', '600 ms', '2.5 s', '90 s', '2 h']);
  });
});
