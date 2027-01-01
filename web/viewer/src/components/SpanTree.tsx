// The span tree with its timeline (Paper, "Viewer — Trace detail", left panel): one row of 36 px per span, indented
// by depth, a mark for its kind, the hits of the search, its duration, and its bar on the trace's time axis.
//
// A tree of more than DRAW_ALL spans draws only the rows near the visible part of its scroll area (lib/window.ts),
// with empty blocks of the same height in place of the others. A row renders again only when its own values change.

import { memo, useCallback, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type RefObject } from 'react';
import { flushSync } from 'react-dom';
import { duration, int } from '../lib/format';
import { bar, tickLabel, ticks, type Row } from '../lib/tree';
import { DRAW_ALL, drawn, firstVisible, near, type Part } from '../lib/window';
import type { Side } from '../lib/search';
import type { TraceSpan } from '../lib/types';

export type Kind = 'root' | 'model' | 'tool' | 'agent' | 'other';

export function kindOf(s: TraceSpan, depth: number): Kind {
  if (depth === 0) return 'root';
  if (s.kind === 'model_generation') return 'model';
  if (s.kind === 'tool_call') return 'tool';
  if (s.kind === 'agent_run') return 'agent';
  return 'other';
}

export function KindMark({ kind, failed }: { kind: Kind; failed: boolean }) {
  if (kind === 'root')
    return (
      <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
        <circle cx="5" cy="5" r="4.25" className={`fill-ground ${failed ? 'stroke-fail' : 'stroke-ink'}`} strokeWidth="1.5" />
        <path d="M5 0.75 A4.25 4.25 0 0 0 5 9.25 Z" className={failed ? 'fill-fail' : 'fill-ink'} />
      </svg>
    );
  if (kind === 'model') return <span className={`h-2 w-2 rounded-[2px] ${failed ? 'bg-fail' : 'bg-ink'}`} />;
  if (kind === 'agent') return <span className={`h-2 w-2 rounded-full border-[1.5px] ${failed ? 'border-fail' : 'border-muted'}`} />;
  return <span className={`h-2 w-2 rounded-[2px] border-[1.5px] ${failed ? 'border-fail' : 'border-muted'}`} />;
}

/** The height of a row (h-9) at the usual font size, until a row is measured. */
const ROW = 36;
/** A printed page can be higher than the window: A4 at a scale of 10% is 11,230 px. */
const PAPER = 12_000;

const KIND_WORDS: Record<Kind, string> = { root: 'the root span', model: 'a model call', tool: 'a tool call', agent: 'an agent run', other: 'a span' };

export interface TreeProps {
  rows: Row[];
  t0: number;
  t1: number;
  selected: string | null;
  onSelect: (spanId: string) => void;
  /** Spans that match the search: the number of hits in their text, or null while it is not counted. */
  hits: Map<string, number | null>;
  query: string | null;
  /** The side that the search is on; none: both. */
  side?: Side;
  more: { left: number; total: number; loading: boolean; load: () => void } | null;
}

interface RowProps {
  span: TraceSpan;
  depth: number;
  isSel: boolean;
  hits: number | null | undefined;
  t0: number;
  t1: number;
  scale: number;
  /** The place in the whole tree and its size, for a screen reader: only when not every row is drawn. */
  pos: number | undefined;
  size: number | undefined;
  onSelect: (spanId: string) => void;
}

/** One row. Memoized: a new selection renders two rows, not every row of the tree. */
const TreeRow = memo(function TreeRow({ span: s, depth, isSel, hits: h, t0, t1, scale, pos, size, onSelect }: RowProps) {
  const kind = kindOf(s, depth);
  const b = bar(s, t0, t1, scale, 100);
  const color = s.hasError ? 'bg-fail' : kind === 'root' ? 'bg-bar-root' : kind === 'model' ? 'bg-ink' : 'bg-bar-mid';
  return (
    <div
      role="option"
      aria-selected={isSel}
      aria-posinset={pos}
      aria-setsize={size}
      data-span={s.spanId}
      data-testid="span-row"
      onClick={() => onSelect(s.spanId)}
      title={`${s.name || '(no name)'}: ${KIND_WORDS[kind]}${s.model ? `, ${s.model}` : ''}${s.hasError ? ', failed' : ''}`}
      className={`relative grid h-9 cursor-pointer grid-cols-[288px_minmax(120px,1fr)] items-center gap-4 rounded ${isSel ? 'bg-select' : 'hover:bg-select/60'}`}
    >
      {isSel ? <span className="absolute top-0 -left-6 h-9 w-[3px] bg-ink" aria-hidden="true" /> : null}
      <span className="flex min-w-0 items-center gap-2" style={{ paddingLeft: `${Math.min(depth, 8) * 18}px` }}>
        <span className="flex w-3.5 shrink-0 justify-center">
          <KindMark kind={kind} failed={s.hasError} />
        </span>
        <span className={`min-w-0 flex-1 truncate text-[13px] leading-4 whitespace-pre ${s.hasError ? 'text-fail' : ''} ${kind === 'root' || isSel ? 'font-semibold' : ''}`}>
          {s.name || '(no name)'}
          {s.hasError ? ' · failed' : ''}
        </span>
        <span className="flex w-6 shrink-0 justify-center">
          {h !== undefined ? (
            <span className="flex min-w-[17px] justify-center rounded-full bg-hit px-1.5 py-px font-mono text-[11px] leading-[14px] font-semibold text-hit-ink" title={h === null ? 'matches the search' : `${int(h)} hits of the search in this span`} data-testid="span-hits">
              {h === null ? '•' : h > 99 ? '99+' : h}
            </span>
          ) : null}
        </span>
        <span className={`w-[52px] shrink-0 text-right font-mono text-[12px] leading-4 ${s.hasError ? 'text-fail' : isSel ? 'text-ink' : 'text-muted'}`}>
          {s.endedAt == null ? 'running' : duration(s.endedAt - s.startedAt)}
        </span>
      </span>
      <span className="relative h-9" aria-hidden="true">
        <span className={`absolute top-3.5 h-2 rounded-[2px] ${color}`} style={{ left: `${b.left}%`, width: `max(3px, ${b.width}%)` }} />
      </span>
    </div>
  );
});

/**
 * The part of the rows to draw, from the scroll area around the list (the nearest <section>), and the measured height
 * of a row (36 px; it follows the font size of the browser). When the rows change, the first visible row stays where
 * it is on the screen.
 */
function useView(list: RefObject<HTMLDivElement | null>, rows: Row[]) {
  const [state, setState] = useState<{ view: Part; rowHeight: number }>({ view: [0, 0], rowHeight: ROW });
  const before = useRef(rows);
  const look = useCallback((least = 0) => {
    const el = list.current;
    const area = el?.closest('section');
    if (!el || !area || before.current.length <= DRAW_ALL) return;
    const height = heightOf(el);
    const view = near(before.current.length, scrolled(el, area), Math.max(least, area.clientHeight), height);
    setState((s) => (s.rowHeight === height && s.view[0] === view[0] && s.view[1] === view[1] ? s : { view, rowHeight: height }));
  }, [list]);

  useLayoutEffect(() => {
    const el = list.current;
    const area = el?.closest('section');
    if (!el || !area) return;
    // Drawn before the frame of this scroll is painted: no empty frame after a jump of the scroll bar.
    const onScroll = () => flushSync(() => look());
    area.addEventListener('scroll', onScroll, { passive: true });
    const ro = new ResizeObserver(() => look());
    ro.observe(area);
    ro.observe(el);
    const onPrint = () => flushSync(() => look(PAPER));
    const afterPrint = () => look();
    window.addEventListener('beforeprint', onPrint);
    window.addEventListener('afterprint', afterPrint);
    return () => {
      window.removeEventListener('beforeprint', onPrint);
      window.removeEventListener('afterprint', afterPrint);
      area.removeEventListener('scroll', onScroll);
      ro.disconnect();
    };
  }, [list, look]);

  useLayoutEffect(() => {
    const old = before.current;
    before.current = rows;
    const el = list.current;
    const area = el?.closest('section');
    if (el && area && old !== rows && old.length && area.scrollTop > 0) {
      const height = heightOf(el);
      const was = firstVisible(old.length, scrolled(el, area), height);
      const id = old[was].span.spanId;
      const is = rows.findIndex((r) => r.span.spanId === id);
      if (is >= 0 && is !== was) area.scrollTop += (is - was) * height;
    }
    look();
  }, [rows, list, look]);
  return state;
}

/** The height of a drawn row, in px. */
const heightOf = (el: Element) => el.querySelector('[data-span]')?.getBoundingClientRect().height || ROW;

/** How far the top of the list is above the top of the scroll area, in px. */
const scrolled = (el: Element, area: Element) => area.getBoundingClientRect().top - el.getBoundingClientRect().top;

export function SpanTree({ rows, t0, t1, selected, onSelect, hits, query, side, more }: TreeProps) {
  const { ticks: marks, scale } = ticks(t1 - t0);
  const list = useRef<HTMLDivElement>(null);
  const at = useMemo(() => rows.findIndex((r) => r.span.spanId === selected), [rows, selected]);
  // The caller's function is new on each render: the rows get one that stays the same.
  const latest = useRef(onSelect);
  useLayoutEffect(() => {
    latest.current = onSelect;
  });
  const select = useCallback((id: string) => latest.current(id), []);
  const all = rows.length <= DRAW_ALL;
  const { view, rowHeight } = useView(list, rows);
  const move = (e: KeyboardEvent) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    e.preventDefault();
    const next = rows[Math.max(0, Math.min(rows.length - 1, at + (e.key === 'ArrowDown' ? 1 : -1)))];
    if (next) {
      onSelect(next.span.spanId);
      // Always there: `drawn` keeps the rows next to the selected one, also when they are far from the visible part.
      list.current?.querySelector(`[data-span="${CSS.escape(next.span.spanId)}"]`)?.scrollIntoView({ block: 'nearest' });
    }
  };
  const row = (i: number) => {
    const { span: s, depth } = rows[i];
    return (
      <TreeRow
        key={`s${s.spanId}`}
        span={s}
        depth={depth}
        isSel={i === at}
        hits={hits.get(s.spanId)}
        t0={t0}
        t1={t1}
        scale={scale}
        pos={all ? undefined : i + 1}
        size={all ? undefined : rows.length}
        onSelect={select}
      />
    );
  };
  const body = [];
  let end = 0;
  const gap = (to: number) => {
    if (to > end) body.push(<div key={`gap${body.length}`} role="presentation" data-testid="span-gap" style={{ height: `${(to - end) * rowHeight}px` }} />);
  };
  for (const [from, to] of all ? [[0, rows.length]] : drawn(rows.length, view, at)) {
    gap(from);
    for (let i = from; i < to; i++) body.push(row(i));
    end = to;
  }
  gap(rows.length);
  return (
    // useView keeps the visible rows in place when rows come in above them, in every browser: so not the browser too.
    <div className="flex min-h-full flex-col [overflow-anchor:none]">
      <div className="sticky top-0 z-10 grid h-11 shrink-0 grid-cols-[288px_minmax(120px,1fr)] items-center gap-4 border-b border-line bg-ground">
        <span className="text-[12px] leading-4 font-medium text-muted">Span</span>
        <span className="flex justify-between font-mono text-[11px] leading-[14px] text-muted" aria-label="Time from the start of the trace">
          {marks.map((m) => (
            <span key={m}>{tickLabel(m)}</span>
          ))}
        </span>
      </div>
      <div ref={list} role="listbox" aria-label="Spans" tabIndex={0} onKeyDown={move} className="outline-none" data-testid="span-tree">
        {body}
        {more ? (
          <button type="button" onClick={more.load} disabled={more.loading} className="my-3 rounded-lg border border-line-2 px-3 py-1.5 text-[13px] font-medium hover:bg-press disabled:opacity-60">
            {more.loading ? 'Loading…' : `Show ${int(more.left)} more of ${int(more.total)} spans`}
          </button>
        ) : null}
      </div>
      <div className="mt-auto flex flex-wrap items-center gap-5 border-t border-line pt-5 pb-6 text-[12px] leading-4 text-muted">
        <span className="flex items-center gap-1.5">
          <KindMark kind="model" failed={false} />
          Model call
        </span>
        <span className="flex items-center gap-1.5">
          <KindMark kind="tool" failed={false} />
          Tool
        </span>
        <span className="flex items-center gap-1.5">
          <span className="h-2 w-2 rounded-[2px] bg-fail" />
          Failed
        </span>
        {query ? (
          <span className="flex items-center gap-1.5">
            <span className="rounded-full bg-hit px-[5px] font-mono text-[10px] leading-3 font-semibold text-hit-ink">n</span>
            Hits for <span className="min-w-0 break-words font-mono">{query}</span>
            {side ? ` in the ${side}` : null}
          </span>
        ) : null}
      </div>
    </div>
  );
}
