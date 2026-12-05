// The span tree and the timeline of a trace.

import type { TraceSpan } from './types';

export interface Row {
  span: TraceSpan;
  depth: number;
}

/**
 * The spans of a trace as rows in tree order (a parent, then its children oldest first). A span whose parent is not
 * in the list is a root. Never loops and never recurses: a cycle of parents is shown too, each span once, and a
 * chain of 100,000 spans is fine.
 */
export function spanTree(spans: TraceSpan[]): Row[] {
  const ids = new Set(spans.map((s) => s.spanId));
  const kids = new Map<string, TraceSpan[]>();
  const roots: TraceSpan[] = [];
  for (const s of spans) {
    const p = s.parentSpanId;
    if (p && p !== s.spanId && ids.has(p)) {
      const list = kids.get(p);
      if (list) list.push(s);
      else kids.set(p, [s]);
    } else roots.push(s);
  }
  const byStart = (a: TraceSpan, b: TraceSpan) => a.startedAt - b.startedAt;
  roots.sort(byStart);
  for (const list of kids.values()) list.sort(byStart);
  const out: Row[] = [];
  const seen = new Set<string>();
  const walk = (root: TraceSpan) => {
    const stack: [TraceSpan, number][] = [[root, 0]];
    while (stack.length) {
      const [s, depth] = stack.pop()!;
      if (seen.has(s.spanId)) continue;
      seen.add(s.spanId);
      out.push({ span: s, depth });
      const c = kids.get(s.spanId) ?? [];
      for (let i = c.length - 1; i >= 0; i--) stack.push([c[i], depth + 1]);
    }
  };
  roots.forEach(walk);
  spans.forEach(walk); // spans in a cycle of parents
  return out;
}

/** The first start and the last end (or start) of the spans. */
export function extent(spans: TraceSpan[]): { t0: number; t1: number } {
  let t0 = Infinity;
  let t1 = -Infinity;
  for (const s of spans) {
    t0 = Math.min(t0, s.startedAt);
    t1 = Math.max(t1, s.endedAt ?? s.startedAt);
  }
  return Number.isFinite(t0) ? { t0, t1: Math.max(t0, t1) } : { t0: 0, t1: 0 };
}

/** Where a span's bar sits on a timeline of `width` from `t0` over `scale` ms: left and width in the same unit. A
 * span with no end runs to the end of the trace (`t1`). */
export function bar(span: TraceSpan, t0: number, t1: number, scale: number, width: number): { left: number; width: number } {
  const total = Math.max(1, scale);
  const end = span.endedAt ?? t1;
  const left = Math.min(width, Math.max(0, ((span.startedAt - t0) / total) * width));
  const w = Math.min(width - left, Math.max(0, ((end - span.startedAt) / total) * width));
  return { left, width: w };
}

/** Round sizes of a step of the time axis, times a power of ten. */
const NICE = [1, 1.5, 2, 2.5, 3, 4, 5, 6, 7.5, 8, 10];

/**
 * The ticks of a time axis that covers `total` ms: 4 equal steps of a round size (`NICE` times a power of ten), the
 * last at or after `total`. Returns the tick values in ms (5 of them, from 0) and the axis length.
 */
export function ticks(total: number): { ticks: number[]; scale: number } {
  const want = Math.max(1, total) / 4;
  const pow = 10 ** Math.floor(Math.log10(want));
  const step = NICE.map((m) => m * pow).find((s) => s >= want * (1 - 1e-9)) ?? 10 * pow;
  return { ticks: [0, 1, 2, 3, 4].map((i) => i * step), scale: 4 * step };
}

/** A tick as text: `0`, `2.5 s`, `500 ms`, `2 min`. */
export function tickLabel(ms: number): string {
  if (ms === 0) return '0';
  if (ms < 1000) return `${+ms.toPrecision(3)} ms`;
  if (ms < 120_000) return `${+(ms / 1000).toPrecision(3)} s`;
  if (ms < 7_200_000) return `${+(ms / 60_000).toPrecision(3)} min`;
  return `${+(ms / 3_600_000).toPrecision(3)} h`;
}
