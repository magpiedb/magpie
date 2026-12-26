// The rows of the span tree that are drawn and rendered (F191). A new selection renders two rows, not all of them;
// a tree over DRAW_ALL spans has only the rows near the visible part in the page, and the visible rows are the same
// as in a tree with every row. jsdom has no layout: the one of the page (rows of 36 px under a header of 44 px in a
// scroll area) is computed here.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { SpanTree } from '../components/SpanTree';
import * as tree from '../lib/tree';
import type { TraceSpan } from '../lib/types';
import { DRAW_ALL } from '../lib/window';

let renders = 0;
vi.mock('../lib/tree', async (original) => {
  const real = await original<typeof tree>();
  return { ...real, bar: (...a: Parameters<typeof real.bar>) => (renders++, real.bar(...a)) }; // once per row that renders
});

const ROW = 36;
const HEAD = 44;
const VIEW = 720;
let scrollTop = 0;

const area = () => document.querySelector('section')!;
const list = () => screen.getByTestId('span-tree');
const height = (e: Element) => (e.hasAttribute('data-span') ? ROW : parseFloat((e as HTMLElement).style.height) || 0);

beforeEach(() => {
  scrollTop = 0;
  vi.spyOn(Element.prototype, 'clientHeight', 'get').mockImplementation(function (this: Element) {
    return this.localName === 'section' ? VIEW : 0;
  });
  vi.spyOn(Element.prototype, 'scrollTop', 'get').mockImplementation(() => scrollTop);
  vi.spyOn(Element.prototype, 'scrollTop', 'set').mockImplementation((y) => void (scrollTop = y));
  vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    const top = this.getAttribute('role') === 'listbox' ? HEAD - scrollTop : 0;
    return { top, height: height(this) } as DOMRect;
  });
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const span = (i: number, extra: Partial<TraceSpan> = {}): TraceSpan => ({ spanId: `s${i}`, parentSpanId: i ? 's0' : null, name: `step ${i}`, kind: 'tool_call', startedAt: i, endedAt: i + 5, hasError: false, inputTokens: 0, outputTokens: 0, ...extra });
const spans = (n: number) => Array.from({ length: n }, (_, i) => span(i));

function page(rows: tree.Row[], selected: string | null, onSelect: (id: string) => void = () => {}) {
  // New functions and maps on each render, as TracePage gives them.
  return (
    <section>
      <SpanTree rows={rows} t0={0} t1={100_000} selected={selected} onSelect={(id) => onSelect(id)} hits={new Map([['s3', 2]])} query={null} more={null} />
    </section>
  );
}
const scroll = (y: number) => {
  scrollTop = y;
  fireEvent.scroll(area());
};
/** The rows that a reader sees: their text and where they are, from the blocks above them. */
function visible(): string[] {
  const out: string[] = [];
  let y = HEAD - scrollTop;
  for (const e of list().children) {
    const h = height(e);
    if (y + h > 0 && y < VIEW) out.push(`${y} ${e.getAttribute('data-span')} ${e.getAttribute('aria-selected')} ${e.textContent}`);
    y += h;
  }
  return out;
}
/** What `visible` must be, from the rows alone. */
function expected(rows: tree.Row[], selected: string): string[] {
  const out: string[] = [];
  rows.forEach(({ span: s }, i) => {
    const y = HEAD - scrollTop + i * ROW;
    if (y + ROW > 0 && y < VIEW) out.push(`${y} ${s.spanId} ${s.spanId === selected} ${s.name}${s.spanId === 's3' ? '2' : ''}5 ms`);
  });
  return out;
}

describe('the rows of the span tree', () => {
  it('a new selection renders the two rows that change', () => {
    const rows = tree.spanTree(spans(DRAW_ALL));
    const { rerender } = render(page(rows, 's7'));
    expect(screen.getAllByTestId('span-row')).toHaveLength(DRAW_ALL);
    renders = 0;
    rerender(page(rows, 's8'));
    expect(renders).toBe(2);
    expect(document.querySelectorAll('[aria-selected=true]')).toHaveLength(1);
  });

  it('a tree of up to DRAW_ALL spans has every row in the page, one more span has a few', () => {
    const { rerender } = render(page(tree.spanTree(spans(DRAW_ALL)), 's0'));
    expect(screen.getAllByTestId('span-row')).toHaveLength(DRAW_ALL);
    expect(screen.queryAllByTestId('span-gap')).toHaveLength(0);
    expect(screen.getAllByTestId('span-row')[4].hasAttribute('aria-setsize')).toBe(false);
    rerender(page(tree.spanTree(spans(DRAW_ALL + 1)), 's0'));
    expect(screen.getAllByTestId('span-row').length).toBeLessThan(80);
    expect(screen.getAllByTestId('span-row')[4].getAttribute('aria-setsize')).toBe(String(DRAW_ALL + 1));
    expect(screen.getAllByTestId('span-row')[4].getAttribute('aria-posinset')).toBe('5');
  });

  it('shows the same rows at the same places as the whole list, at any scroll position and selection', () => {
    const rows = tree.spanTree(spans(10_000));
    const { rerender } = render(page(rows, 's0'));
    let x = 191;
    const next = (n: number) => (x = (Math.imul(x, 1103515245) + 12345) & 0x7fffffff) % n;
    for (let k = 0; k < 40; k++) {
      const selected = `s${next(10_000)}`;
      rerender(page(rows, selected));
      scroll(next(10_000 * ROW + HEAD - VIEW));
      expect(visible()).toEqual(expected(rows, selected));
      expect([...list().children].reduce((h, e) => h + height(e), 0)).toBe(10_000 * ROW);
      expect(screen.getAllByTestId('span-row').length).toBeLessThan(80);
    }
  });

  it('an arrow key scrolls to the next row, also when the selected row is far from the visible part', () => {
    const rows = tree.spanTree(spans(10_000));
    const to: (string | null)[] = [];
    vi.spyOn(Element.prototype, 'scrollIntoView').mockImplementation(function (this: Element) {
      to.push(this.getAttribute('data-span'));
    });
    const chosen: string[] = [];
    const { rerender } = render(page(rows, 's9000', (id) => chosen.push(id)));
    fireEvent.keyDown(list(), { key: 'ArrowDown' });
    fireEvent.keyDown(list(), { key: 'ArrowUp' });
    scroll(100_000);
    rerender(page(rows, 'not loaded yet', (id) => chosen.push(id)));
    fireEvent.keyDown(list(), { key: 'ArrowDown' });
    expect(chosen).toEqual(['s9001', 's8999', 's0']);
    expect(to).toEqual(chosen);
  });

  it('keeps the visible rows where they are when spans come in above them', () => {
    for (const n of [DRAW_ALL - 100, 5000]) {
      const before = spans(n);
      const { rerender } = render(page(tree.spanTree(before), 's9'));
      scroll(n * 18 + 7);
      const was = visible();
      // 300 children of the second span: all of them above the visible rows.
      const more = Array.from({ length: 300 }, (_, i) => span(1, { spanId: `new${i}`, parentSpanId: 's1', name: `new ${i}` }));
      act(() => rerender(page(tree.spanTree([...before, ...more]), 's9')));
      expect(visible()).toEqual(was);
      expect(scrollTop).toBe(n * 18 + 7 + 300 * ROW);
      cleanup();
    }
  });

  it('at the top the view stays at the top when spans come in', () => {
    const before = spans(5000);
    const { rerender } = render(page(tree.spanTree(before), 's9'));
    act(() => rerender(page(tree.spanTree([...before, span(-1, { parentSpanId: null })]), 's9')));
    expect(scrollTop).toBe(0);
    expect(visible()[0]).toContain('s-1 ');
  });

  it('draws enough rows for a printed page', () => {
    render(page(tree.spanTree(spans(5000)), 's0'));
    act(() => void window.dispatchEvent(new Event('beforeprint')));
    expect(screen.getAllByTestId('span-row').length * ROW).toBeGreaterThan(11_230);
    act(() => void window.dispatchEvent(new Event('afterprint')));
    expect(screen.getAllByTestId('span-row').length).toBeLessThan(80);
  });
});
