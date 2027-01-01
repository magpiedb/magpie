// The table of traces (Paper, "Viewer — Trace list"): a dot (red: failed), the start, the name and the first match
// of the search (marked yellow), the model, tokens, cost, and the duration with a bar. Used by the trace list and
// by a session.

import { useMemo } from 'react';
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { m } from 'motion/react';
import { api, enc } from '../lib/api';
import { dash, dateTime, int, nanos, started, took } from '../lib/format';
import { firstHitOf } from '../lib/firstHit';
import { firstMatch } from '../lib/highlight';
import { modelsOf } from '../lib/models';
import { textFilter, type Side } from '../lib/search';
import type { Span, TraceRef } from '../lib/types';
import { Highlight } from './ui';

/** The fixed columns (px): dot, started, model, tokens, cost, duration. */
const COLS = 'grid-cols-[10px_104px_minmax(0,1fr)_128px_72px_72px_148px]';

export function TraceHead({ title = 'Trace and first match' }: { title?: string }) {
  const h = 'text-[12px] leading-4 font-medium text-muted';
  return (
    <div className={`grid h-10 items-center gap-5 border-b border-line px-1 ${COLS}`} role="row">
      <span />
      <span className={h} role="columnheader">
        Started
      </span>
      <span className={h} role="columnheader">
        {title}
      </span>
      <span className={h} role="columnheader">
        Model
      </span>
      <span className={`${h} text-right`} role="columnheader">
        Tokens
      </span>
      <span className={`${h} text-right`} role="columnheader">
        Cost
      </span>
      <span className={h} role="columnheader">
        Duration
      </span>
    </div>
  );
}

/** The models of a trace: sums of its spans (no stored text is read), shared with the other rows (lib/models.ts). */
function useModels(traceId: string) {
  return useQuery({
    queryKey: ['models', traceId] as const,
    queryFn: modelsOf,
    select: (d) => d.rows.filter((r) => typeof r.key === 'string').sort((a, b) => b.count - a.count).map((r) => r.key as string),
    staleTime: 60_000,
  });
}

function Models({ traceId }: { traceId: string }) {
  const { data } = useModels(traceId);
  if (!data) return <span className="text-muted"> </span>;
  if (!data.length) return <span className="text-muted">{dash}</span>;
  return (
    <span className="flex min-w-0 items-center gap-1.5" title={data.join(', ')}>
      <span className="truncate rounded-[5px] border border-line-2 px-2 py-[3px] font-mono text-[12px] leading-4">{data[0]}</span>
      {data.length > 1 ? <span className="shrink-0 font-mono text-[12px] text-muted">+{data.length - 1}</span> : null}
    </span>
  );
}

/**
 * The first span of a trace (oldest first) whose text matches the search, read whole: for a row whose own input and
 * output do not show the match, so the row can show where it is (D-ui-11). The rows share the searches for it
 * (lib/firstHit.ts); the read of the span is the row's own, and shares its cache with the trace page, so opening the
 * trace reads it again for free.
 */
function useFirstHit({ traceId, spanCount }: TraceRef, q: string | undefined, side: Side | undefined, enabled: boolean) {
  const tf = enabled && q ? textFilter(q, side) : null;
  const hit = useQuery({
    queryKey: ['first-hit', traceId, q ?? '', side] as const,
    queryFn: (c) => firstHitOf(c, spanCount),
    enabled: !!tf,
    staleTime: 30_000,
  });
  const id = tf ? (hit.data?.spans[0]?.spanId ?? null) : null;
  const span = useQuery({
    queryKey: ['span', traceId, id],
    queryFn: ({ signal }) => api<Span>(`/v1/traces/${enc(traceId)}/spans/${enc(id!)}`, undefined, signal),
    enabled: !!id,
    staleTime: 30_000,
  });
  return id ? span.data : undefined;
}

/** The most characters of a step's text a row shows. */
const SHOWN = 300;

/** The first mark in a step's input, else its output (only the side of the search, when it has one), cut to SHOWN characters; null when the text has none. */
function stepMatch(span: Span, re: RegExp | null, side?: Side) {
  for (const s of side ? [side] : (['input', 'output'] as const)) {
    const m = firstMatch(span[s] ?? '', re);
    if (!m.hits.length) continue;
    if (m.text.length <= SHOWN) return m;
    return { ...m, text: m.text.slice(0, SHOWN) + '…', hits: m.hits.filter(([, end]) => end <= SHOWN) };
  }
  return null;
}

/**
 * One trace. `re`: the search, to mark its first match in the preview; `side`: the text it is on (none: both). `deep`: may ask for the first matching step
 * when the preview has no mark (false while the list still shows the rows of the previous search). `scale`: the duration of a full bar (the
 * slow 1 in 20 of the list; a longer trace has a full bar).
 */
export function TraceRow({ t, re, scale, search, side, index = 0, deep: findDeep = false }: { t: TraceRef; re: RegExp | null; scale: number; search?: string; side?: Side; index?: number; deep?: boolean }) {
  const failed = t.errorCount > 0;
  const input = firstMatch(t.inputPreview ?? '', side === 'output' ? null : re);
  const output = firstMatch(t.outputPreview ?? '', side === 'input' ? null : re);
  // The line with the first hit: the input when it has one, else the output, else the input.
  let shown = input.hits.length || !output.hits.length ? (input.text ? input : output) : output;
  let role = shown === input ? (input.role ?? 'input') : (output.role ?? 'output');
  // The match is in a deeper step: show that step's name and the words around the match (D-ui-11).
  const deep = useFirstHit(t, search, side, findDeep && !!re && !input.hits.length && !output.hits.length);
  const d = useMemo(() => (deep ? stepMatch(deep, re, side) : null), [deep, re, side]);
  if (deep && d) {
    shown = d;
    role = deep.name || deep.kind || 'step';
  }
  const ms = t.endedAt != null ? t.endedAt - t.startedAt : null;
  const fill = ms == null ? 0 : Math.min(1, ms / Math.max(1, scale));
  return (
    <m.div
      role="row"
      initial={{ opacity: 0, y: 4 }}
      animate={{ opacity: 1, y: 0 }}
      transition={{ duration: 0.2, delay: Math.min(index, 20) * 0.015 }}
    >
      <Link
        to="/trace/$traceId"
        params={{ traceId: t.traceId }}
        search={search ? { q: search, in: side } : {}}
        className={`grid h-16 items-center gap-5 border-b border-line px-1 transition-colors hover:bg-select ${COLS}`}
        data-testid="trace-row"
      >
        <span className="flex justify-center" title={failed ? `${int(t.errorCount)} failed span${t.errorCount > 1 ? 's' : ''}` : 'no failed span'}>
          <span className={`h-2 w-2 rounded-full ${failed ? 'bg-fail' : 'bg-line-strong'}`} data-failed={failed || undefined} />
        </span>
        <span className="font-mono text-[13px] leading-4" title={dateTime(t.startedAt)}>
          {started(t.startedAt)}
        </span>
        <span className="flex min-w-0 flex-col gap-[5px] overflow-hidden">
          <span className="truncate text-[14px] leading-[18px] font-semibold" data-testid="trace-name">
            {t.name || '(no name)'}
          </span>
          {shown.text ? (
            <span className="truncate text-[13px] leading-4 whitespace-pre text-muted" data-testid="trace-match">
              <span className="inline-block max-w-[45%] truncate align-bottom">{role}</span>
              {'  ›  '}
              <span className="[&_mark]:text-hit-ink [&>span]:text-muted">
                <Highlight text={shown.text} rs={shown.hits} />
              </span>
            </span>
          ) : null}
        </span>
        <Models traceId={t.traceId} />
        <span className="text-right font-mono text-[13px] leading-4" title={`${int(t.inputTokens)} in, ${int(t.outputTokens)} out`}>
          {int(t.inputTokens + t.outputTokens)}
        </span>
        <span className="text-right font-mono text-[13px] leading-4">{t.costNanos ? nanos(t.costNanos) : dash}</span>
        <span className="flex items-center gap-2.5">
          <span className={`w-[54px] shrink-0 text-right font-mono text-[13px] leading-4 ${failed ? 'text-fail' : ''}`}>{took(t.startedAt, t.endedAt)}</span>
          <span className="flex h-1.5 w-[84px] shrink-0 overflow-hidden rounded-[3px] bg-track" aria-hidden="true">
            <span className={`h-1.5 rounded-[3px] ${failed ? 'bg-fail' : 'bg-bar-mid'}`} style={{ width: `${fill * 84}px` }} />
          </span>
        </span>
      </Link>
    </m.div>
  );
}
