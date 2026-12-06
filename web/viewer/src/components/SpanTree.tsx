// The span tree with its timeline (Paper, "Viewer — Trace detail", left panel): one row of 36 px per span, indented
// by depth, a mark for its kind, the hits of the search, its duration, and its bar on the trace's time axis.

import { useRef, type KeyboardEvent } from 'react';
import { duration, int } from '../lib/format';
import { bar, tickLabel, ticks, type Row } from '../lib/tree';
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
  more: { left: number; total: number; loading: boolean; load: () => void } | null;
}

export function SpanTree({ rows, t0, t1, selected, onSelect, hits, query, more }: TreeProps) {
  const { ticks: marks, scale } = ticks(t1 - t0);
  const list = useRef<HTMLDivElement>(null);
  const move = (e: KeyboardEvent) => {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    e.preventDefault();
    const i = rows.findIndex((r) => r.span.spanId === selected);
    const next = rows[Math.max(0, Math.min(rows.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))];
    if (next) {
      onSelect(next.span.spanId);
      list.current?.querySelector(`[data-span="${CSS.escape(next.span.spanId)}"]`)?.scrollIntoView({ block: 'nearest' });
    }
  };
  return (
    <div className="flex min-h-full flex-col">
      <div className="sticky top-0 z-10 grid h-11 shrink-0 grid-cols-[288px_minmax(120px,1fr)] items-center gap-4 border-b border-line bg-ground">
        <span className="text-[12px] leading-4 font-medium text-muted">Span</span>
        <span className="flex justify-between font-mono text-[11px] leading-[14px] text-muted" aria-label="Time from the start of the trace">
          {marks.map((m) => (
            <span key={m}>{tickLabel(m)}</span>
          ))}
        </span>
      </div>
      <div ref={list} role="listbox" aria-label="Spans" tabIndex={0} onKeyDown={move} className="outline-none" data-testid="span-tree">
        {rows.map(({ span: s, depth }) => {
          const kind = kindOf(s, depth);
          const isSel = s.spanId === selected;
          const b = bar(s, t0, t1, scale, 100);
          const h = hits.get(s.spanId);
          const color = s.hasError ? 'bg-fail' : kind === 'root' ? 'bg-bar-root' : kind === 'model' ? 'bg-ink' : 'bg-bar-mid';
          return (
            <div
              key={s.spanId}
              role="option"
              aria-selected={isSel}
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
        })}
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
          </span>
        ) : null}
      </div>
    </div>
  );
}
