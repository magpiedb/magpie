// The legend under the span tree names the search. A phrase search is typed with its own quotes ("refund policy"):
// the legend shows the query as typed, never wrapped in a second pair of quotes.

import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import { SpanTree } from '../components/SpanTree';
import type { TraceSpan } from '../lib/types';

afterEach(cleanup);

const span: TraceSpan = { spanId: 's1', parentSpanId: null, name: 'root', kind: 'agent_run', startedAt: 1_796_000_000_000, endedAt: 1_796_000_001_000, hasError: false, inputTokens: 0, outputTokens: 0 };

function legend(query: string | null): HTMLElement | null {
  render(<SpanTree rows={[{ span, depth: 0 }]} t0={span.startedAt} t1={span.endedAt!} selected={null} onSelect={() => {}} hits={new Map()} query={query} more={null} />);
  return screen.queryByText(/^Hits for/);
}

describe('the hits legend of the span tree', () => {
  it('shows a phrase with its own quotes exactly once', () => {
    expect(legend('"refund policy"')?.textContent).toBe('nHits for "refund policy"');
  });

  it('shows a plain word as typed, with no quotes of its own', () => {
    expect(legend('refund')?.textContent).toBe('nHits for refund');
  });

  it('has no legend without a search', () => {
    expect(legend(null)).toBeNull();
  });
});
