// One trace (Paper, "Viewer — Trace detail (light / dark)"): the way back, the name and id, the totals, the scores
// of the trace, then the span tree with its timeline on the left and the selected span on the right.

import { useMemo, type ReactNode } from 'react';
import { getRouteApi, Link, useNavigate } from '@tanstack/react-router';
import { useInfiniteQuery, useQueries, useQuery } from '@tanstack/react-query';
import { api, enc } from '../lib/api';
import { clockMs, dash, dateTime, duration, int, nanos, took } from '../lib/format';
import { count, matcherOf } from '../lib/highlight';
import { FEW, textFilter, timeRange, type ListSearch, type WhySearch } from '../lib/search';
import { extent, spanTree } from '../lib/tree';
import type { Score, Span, SpanList, TraceList, TraceRef, TraceSpanList } from '../lib/types';
import { SpanDetail, spanText, useSpan } from '../components/SpanDetail';
import { SpanTree } from '../components/SpanTree';
import { CopyButton, Loading, Problem } from '../components/ui';
import { lastListSearch } from './TracesPage';

const route = getRouteApi('/trace/$traceId');
const SPAN_PAGE = 2000;
/** The most matching spans whose hits are counted (each count reads the whole span). */
const COUNTED = 30;

export function TracePage() {
  const { traceId } = route.useParams();
  const search = route.useSearch();
  const navigate = useNavigate({ from: '/trace/$traceId' });

  const summary = useQuery({
    queryKey: ['trace', traceId],
    queryFn: ({ signal }) => api<TraceList>('/v1/traces/find', { filter: { traceId }, limit: 1, previewChars: 0 }, signal),
  });
  const spans = useInfiniteQuery({
    queryKey: ['spans', traceId],
    queryFn: ({ pageParam, signal }) => api<TraceSpanList>(`/v1/traces/${enc(traceId)}/spans?limit=${SPAN_PAGE}${pageParam ? `&cursor=${enc(pageParam)}` : ''}`, undefined, signal),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.nextCursor ?? undefined,
  });
  const scores = useQuery({
    queryKey: ['scores', traceId],
    queryFn: ({ signal }) => api<{ scores: Score[] }>(`/v1/traces/${enc(traceId)}/scores`, undefined, signal),
  });

  const t = summary.data?.traces[0];
  const all = useMemo(() => spans.data?.pages.flatMap((p) => p.spans) ?? [], [spans.data]);
  const total = spans.data?.pages[0]?.count ?? 0;
  const rows = useMemo(() => spanTree(all), [all]);
  const { t0, t1 } = useMemo(() => extent(all), [all]);
  const selected = search.span ?? t?.rootSpanId ?? rows[0]?.span.spanId ?? null;
  const root = useSpan(traceId, t?.rootSpanId ?? null);

  // The spans that match the search (the engine decides), and the hits in the text of the first ones.
  const q = search.q;
  const side = search.in;
  const tf = q ? textFilter(q, side) : null;
  const matched = useQuery({
    queryKey: ['matched', traceId, q, side],
    queryFn: ({ signal }) => api<SpanList>('/v1/search', { filter: { ...tf, traceId }, limit: 1000 }, signal),
    enabled: !!tf,
  });
  const re = useMemo(() => matcherOf(q), [q]);
  const ids = matched.data?.spans.map((s) => s.spanId) ?? [];
  const full = useQueries({
    queries: ids.slice(0, COUNTED).map((id) => ({
      queryKey: ['span', traceId, id],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<Span>(`/v1/traces/${enc(traceId)}/spans/${enc(id)}`, undefined, signal),
      staleTime: 30_000,
    })),
  });
  const hits = new Map<string, number | null>();
  ids.forEach((id, i) => {
    const s = i < COUNTED ? full[i]?.data : undefined;
    hits.set(id, s ? Math.max(1, count(spanText(s as Span, side), re)) : null);
  });

  if (summary.isError) return <Page><Problem error={summary.error} /></Page>;
  if (spans.isError) return <Page><Problem error={spans.error} /></Page>;
  if (!summary.data || !spans.data) return <Page><Loading /></Page>;
  if (!t && total === 0)
    return (
      <Page>
        <p className="text-[14px]">No trace with this id.</p>
      </Page>
    );

  const traceScores = scores.data?.scores.filter((s) => !s.spanId) ?? [];
  const spanScores = scores.data?.scores.filter((s) => s.spanId === selected) ?? [];
  const failed = (t?.errorCount ?? 0) > 0;
  const service = root.data?.service;

  return (
    <main className="flex h-[calc(100dvh-56px)] min-h-[560px] flex-col">
      <header className="flex shrink-0 flex-col gap-2.5 border-b border-line px-8 pt-7 pb-6">
        <nav className="flex items-center gap-2 text-[13px] leading-4 text-muted" aria-label="Way back">
          <Link to="/" search={lastListSearch} className="hover:text-ink">
            Traces
          </Link>
          <span>/</span>
          <span>{service || t?.name || traceId}</span>
        </nav>
        <div className="flex flex-wrap items-baseline gap-x-3.5 gap-y-1">
          <h1 className="font-display text-[34px] leading-10 font-extrabold tracking-[-0.025em]" data-testid="trace-title">
            {t?.name || '(no name)'}
          </h1>
          <span className="flex items-center gap-1 font-mono text-[13px] leading-4 text-muted">
            {traceId}
            <CopyButton small label="Copy" text={() => traceId} />
          </span>
          {t && failed && t.name ? <WhyLikeThis t={t} name={t.name} /> : null}
        </div>
        {t ? (
          <p className="flex flex-wrap items-center gap-x-7 gap-y-1 pt-1 text-[13px] leading-4 text-muted" data-testid="trace-facts">
            <span title={dateTime(t.startedAt)}>
              Started <span className="font-mono text-ink">{clockMs(t.startedAt)}</span>
            </span>
            <span>
              Took <span className={`font-mono ${failed ? 'text-fail' : 'text-ink'}`}>{took(t.startedAt, t.endedAt)}</span>
            </span>
            <span>
              <span className="font-mono text-ink">{int(t.spanCount)}</span> span{t.spanCount === 1 ? '' : 's'}
              {failed ? <span className="text-fail">, {int(t.errorCount)} failed</span> : null}
            </span>
            <span title={`${int(t.inputTokens)} in, ${int(t.outputTokens)} out`}>
              <span className="font-mono text-ink">{int(t.inputTokens + t.outputTokens)}</span> tokens
            </span>
            <span className="font-mono text-ink">{t.costNanos ? nanos(t.costNanos) : dash}</span>
            {t.timeToFirstTokenMs != null ? (
              <span>
                first token <span className="font-mono text-ink">{duration(t.timeToFirstTokenMs)}</span>
              </span>
            ) : null}
            {t.userId ? (
              <span>
                user <span className="font-mono text-ink">{t.userId}</span>
              </span>
            ) : null}
            {t.sessionId ? (
              <span>
                session{' '}
                <Link to="/session/$sessionId" params={{ sessionId: t.sessionId }} className="font-mono text-ink underline decoration-line-strong underline-offset-2 hover:decoration-ink">
                  {t.sessionId}
                </Link>
              </span>
            ) : null}
          </p>
        ) : null}
        {traceScores.length ? (
          <p className="flex flex-wrap items-center gap-2 pt-1 text-[13px] leading-4 text-muted" data-testid="trace-scores">
            Scores
            {traceScores.map((s, i) => (
              <span key={i} className="rounded-full border border-line-2 px-2.5 py-0.5 text-ink" title={s.comment ?? undefined}>
                {s.name} <span className="font-mono">{s.type === 'category' ? (s.label ?? dash) : String(s.value)}</span>
                {s.type !== 'category' && s.label ? <span className="text-muted"> {s.label}</span> : null}
              </span>
            ))}
          </p>
        ) : null}
      </header>
      <div className="flex min-h-0 flex-1">
        <section className="w-[min(632px,46vw)] shrink-0 overflow-y-auto border-r border-line px-6" aria-label="Span tree">
          <SpanTree
            rows={rows}
            t0={t0}
            t1={t1}
            selected={selected}
            onSelect={(span) => navigate({ search: (s) => ({ ...s, span }), replace: true })}
            hits={hits}
            query={tf ? (q ?? null) : null}
            side={side}
            more={
              spans.hasNextPage
                ? { left: Math.min(SPAN_PAGE, total - all.length), total, loading: spans.isFetchingNextPage, load: () => spans.fetchNextPage() }
                : null
            }
          />
        </section>
        <section className="min-w-0 flex-1 overflow-y-auto px-10 pt-[26px]" aria-label="The selected span">
          {selected ? <SpanDetail key={selected} traceId={traceId} spanId={selected} q={q} side={side} scores={spanScores} /> : <p className="text-[13px] text-muted">This trace has no spans.</p>}
        </section>
      </div>
    </main>
  );
}

/** The failed runs with the name of this one, in the time range of the list when this run is in it, else of any time. */
function likeThis(t: TraceRef, name: string, list: ListSearch): WhySearch {
  const { from, to } = timeRange(list, Date.now());
  const inside = (from === undefined || t.startedAt >= from) && (to === undefined || t.startedAt < to);
  return inside ? { name, range: list.range, from: list.from, to: list.to } : { name };
}

/** "Why do runs like this fail?": shown when enough runs with this name failed to tell. */
function WhyLikeThis({ t, name }: { t: TraceRef; name: string }) {
  const question = useMemo(() => likeThis(t, name, lastListSearch), [t, name]);
  const failed = useQuery({
    queryKey: ['failed-like', question],
    queryFn: ({ signal }) => api<TraceList>('/v1/traces/find', { filter: { ...timeRange(question, Date.now()), name, hasError: true }, limit: 0 }, signal),
    staleTime: 60_000,
  });
  if ((failed.data?.count ?? 0) < FEW) return null;
  return (
    <Link to="/why" search={question} className="text-[13px] leading-4 font-semibold underline underline-offset-[3px] hover:decoration-2 md:ml-auto" data-testid="why-like-this">
      Why do runs like this fail?
    </Link>
  );
}

function Page({ children }: { children: ReactNode }) {
  return <main className="px-8 pt-11">{children}</main>;
}
