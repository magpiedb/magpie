// Sessions (a feature of the viewer before, kept; no Paper artboard, so in the style of the trace list): the
// sessions newest first, by user and time; one session with its totals, scores and traces.

import { useEffect, useMemo, useState, type FormEvent, type ReactNode } from 'react';
import { getRouteApi, Link, useNavigate } from '@tanstack/react-router';
import { keepPreviousData, useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { api, enc } from '../lib/api';
import { dash, dateTime, int, nanos, started, took } from '../lib/format';
import { RANGE_LABELS, timeRange, type Range } from '../lib/search';
import type { Score, SessionList, SessionTraces } from '../lib/types';
import { ScoreTable } from '../components/SpanDetail';
import { TraceHead, TraceRow } from '../components/TraceTable';
import { Loading, Problem } from '../components/ui';

const list = getRouteApi('/sessions');
const one = getRouteApi('/session/$sessionId');
const PAGE = 50;
/** The most traces of a session drawn at once (the API gives them all). */
const SESSION_ROWS = 500;

export interface SessionsSearch {
  user?: string;
  range?: Range;
  /** datetime-local, for range=custom (as v1). */
  from?: string;
  to?: string;
}

const COLS = 'grid-cols-[10px_104px_minmax(0,1fr)_160px_64px_72px_72px_80px]';

export function SessionsPage() {
  const search = list.useSearch();
  const navigate = useNavigate({ from: '/sessions' });
  const [user, setUser] = useState(search.user ?? '');
  const [range, setRange] = useState<Range>(search.range ?? 'all');
  const [from, setFrom] = useState(search.from ?? '');
  const [to, setTo] = useState(search.to ?? '');
  // The controls follow the URL (Back, Forward, a link): N5.
  useEffect(() => {
    setUser(search.user ?? '');
    setRange(search.range ?? 'all');
    setFrom(search.from ?? '');
    setTo(search.to ?? '');
  }, [search.user, search.range, search.from, search.to]);
  const sessions = useInfiniteQuery({
    queryKey: ['sessions', search],
    queryFn: ({ pageParam, signal }) => {
      const filter: Record<string, unknown> = { ...timeRange({ range: search.range, from: search.from, to: search.to }, Date.now()) };
      if (search.user) filter.userId = search.user;
      return api<SessionList>('/v1/sessions/find', { filter, limit: PAGE, cursor: pageParam }, signal);
    },
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    placeholderData: keepPreviousData,
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const custom = range === 'custom';
    navigate({ search: { user: user.trim() || undefined, range: range === 'all' ? undefined : range, from: custom ? from || undefined : undefined, to: custom ? to || undefined : undefined } });
  };
  const pages = sessions.data?.pages ?? [];
  const rows = pages.flatMap((p) => p.sessions);
  const count = pages[0]?.count;
  // While a new filter runs, the rows of the previous one are marked as such (as on the trace list).
  const old = sessions.isPlaceholderData;
  return (
    <main className="flex flex-col px-8 pt-11 pb-8">
      <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1 pb-6">
        <h1 className="font-display text-[44px] leading-[48px] font-extrabold tracking-[-0.03em]">Sessions</h1>
        <p className="text-[15px] leading-[18px] text-muted" data-testid="sessions-subtitle">
          {old ? 'Searching…' : count === undefined ? '' : `${int(count)} session${count === 1 ? '' : 's'}, newest first`}
        </p>
      </div>
      <form onSubmit={submit} className="flex flex-wrap items-center gap-2 pb-8">
        <input
          value={user}
          onChange={(e) => setUser(e.target.value)}
          placeholder="user id"
          aria-label="User id"
          autoComplete="off"
          className="h-[34px] w-[260px] rounded-lg border border-edge bg-ground px-3 font-mono text-[13px] outline-none"
        />
        <select
          value={range}
          onChange={(e) => {
            const r = e.target.value as Range;
            setRange(r);
            // A range is used at once; "From … to …" waits for its two times and "Find sessions" (as v1).
            if (r !== 'custom') navigate({ search: (s) => ({ ...s, range: r === 'all' ? undefined : r, from: undefined, to: undefined }) });
          }}
          aria-label="Time range"
          className="h-[34px] rounded-lg border border-line-2 bg-ground px-2 text-[13px]"
        >
          {(['all', '15m', '1h', '24h', '7d', '30d', 'custom'] as Range[]).map((r) => (
            <option key={r} value={r}>
              {RANGE_LABELS[r]}
            </option>
          ))}
        </select>
        {range === 'custom' ? (
          <>
            <input type="datetime-local" value={from} onChange={(e) => setFrom(e.target.value)} aria-label="From" className="h-[34px] rounded-lg border border-line-2 bg-ground px-2 font-mono text-[12px]" />
            <input type="datetime-local" value={to} onChange={(e) => setTo(e.target.value)} aria-label="To" className="h-[34px] rounded-lg border border-line-2 bg-ground px-2 font-mono text-[12px]" />
          </>
        ) : null}
        <button type="submit" className="h-[34px] rounded-lg bg-chip px-3.5 text-[13px] font-medium text-chip-ink">
          Find sessions
        </button>
      </form>
      {sessions.isError ? (
        <Problem error={sessions.error} />
      ) : !pages.length ? (
        <Loading />
      ) : rows.length === 0 ? (
        <p className="border-t-[1.5px] border-rule py-6 text-[13px] text-muted">No sessions. A trace is in a session when a span has session.id (OpenTelemetry) or sessionId.</p>
      ) : (
        <div className={`border-t-[1.5px] border-rule ${old ? 'opacity-40' : ''}`} role="table" aria-label="Sessions" data-stale={old || undefined} aria-busy={old || undefined}>
          {old ? (
            <p className="border-b border-line px-1 py-2 text-[13px] text-ink" role="status">
              Searching… the rows below are of the previous filter.
            </p>
          ) : null}
          <div className={`grid h-10 items-center gap-5 border-b border-line px-1 text-[12px] leading-4 font-medium text-muted ${COLS}`} role="row">
            <span />
            <span>Started</span>
            <span>Session, first input and last output</span>
            <span>User</span>
            <span className="text-right">Traces</span>
            <span className="text-right">Tokens</span>
            <span className="text-right">Cost</span>
            <span className="text-right">Duration</span>
          </div>
          {rows.map((s) => (
            <Link key={s.sessionId} to="/session/$sessionId" params={{ sessionId: s.sessionId }} className={`grid h-16 items-center gap-5 border-b border-line px-1 hover:bg-select ${COLS}`} data-testid="session-row">
              <span className="flex justify-center">
                <span className={`h-2 w-2 rounded-full ${s.errorCount ? 'bg-fail' : 'bg-line-strong'}`} />
              </span>
              <span className="font-mono text-[13px]" title={dateTime(s.startedAt)}>
                {started(s.startedAt)}
              </span>
              <span className="flex min-w-0 flex-col gap-[5px]">
                <span className="truncate font-mono text-[13px] font-semibold">{s.sessionId}</span>
                <span className="truncate text-[13px] text-muted">
                  {s.firstInput ? `in  ›  ${oneLine(s.firstInput)}` : ''}
                  {s.firstInput && s.lastOutput ? '   ' : ''}
                  {s.lastOutput ? `out  ›  ${oneLine(s.lastOutput)}` : ''}
                </span>
              </span>
              <span className="truncate font-mono text-[13px]">{s.userId ?? dash}</span>
              <span className="text-right font-mono text-[13px]">{int(s.traceCount)}</span>
              <span className="text-right font-mono text-[13px]">{int(s.inputTokens + s.outputTokens)}</span>
              <span className="text-right font-mono text-[13px]">{s.costNanos ? nanos(s.costNanos) : dash}</span>
              <span className="text-right font-mono text-[13px]">{took(s.startedAt, s.endedAt)}</span>
            </Link>
          ))}
        </div>
      )}
      {pages.length && rows.length && !old ? (
        <div className="flex items-center justify-between pt-5">
          <p className="text-[13px] text-muted">
            Showing {int(rows.length)} of {int(count)} · newest first
          </p>
          {sessions.hasNextPage ? (
            <button type="button" onClick={() => sessions.fetchNextPage()} disabled={sessions.isFetchingNextPage} className="flex h-[34px] items-center rounded-lg border border-edge px-3.5 text-[13px] font-medium hover:bg-press">
              {sessions.isFetchingNextPage ? 'Loading…' : `Load ${int(Math.min(PAGE, (count ?? 0) - rows.length))} more`}
            </button>
          ) : null}
        </div>
      ) : null}
    </main>
  );
}

const oneLine = (s: string) => s.replace(/\s+/g, ' ').trim();

export function SessionPage() {
  const { sessionId } = one.useParams();
  const data = useQuery({ queryKey: ['session', sessionId], queryFn: ({ signal }) => api<SessionTraces>(`/v1/sessions/${enc(sessionId)}`, undefined, signal) });
  const scores = useQuery({ queryKey: ['session-scores', sessionId], queryFn: ({ signal }) => api<{ scores: Score[] }>(`/v1/sessions/${enc(sessionId)}/scores`, undefined, signal) });
  const traces = data.data?.traces ?? [];
  const scale = useMemo(() => Math.max(1, ...traces.map((t) => (t.endedAt ?? t.startedAt) - t.startedAt)), [traces]);
  if (data.isError) return <main className="px-8 pt-11"><Problem error={data.error} /></main>;
  if (!data.data) return <main className="px-8 pt-11"><Loading /></main>;
  const s = data.data.session;
  const facts: [string, ReactNode][] = [
    ['user', s.userId ?? dash],
    ['started', dateTime(s.startedAt)],
    ['took', took(s.startedAt, s.endedAt)],
    ['traces', int(s.traceCount)],
    ['spans', int(s.spanCount)],
    ['failed spans', s.errorCount ? <span className="text-fail">{int(s.errorCount)}</span> : '0'],
    ['tokens', `${int(s.inputTokens)} in · ${int(s.outputTokens)} out`],
    ['cost', s.costNanos ? nanos(s.costNanos) : dash],
  ];
  return (
    <main className="flex flex-col px-8 pt-7 pb-8">
      <nav className="flex items-center gap-2 pb-2.5 text-[13px] leading-4 text-muted" aria-label="Way back">
        <Link to="/sessions" className="hover:text-ink">
          Sessions
        </Link>
        <span>/</span>
      </nav>
      <h1 className="font-mono text-[28px] leading-9 font-bold tracking-[-0.02em] break-all" data-testid="session-title">
        {s.sessionId}
      </h1>
      <p className="flex flex-wrap gap-x-7 gap-y-1 pt-3 text-[13px] leading-4 text-muted">
        {facts.map(([k, v]) => (
          <span key={k}>
            {k} <span className="font-mono text-ink">{v}</span>
          </span>
        ))}
      </p>
      <section className="pt-6" aria-label="Scores of this session">
        <h2 className="text-[13px] font-semibold text-muted">Scores of this session</h2>
        {scores.isError ? <Problem error={scores.error} /> : <ScoreTable scores={scores.data?.scores ?? []} />}
      </section>
      <p className="pt-8 pb-3 text-[13px] text-muted">
        Traces, oldest first{traces.length > SESSION_ROWS ? ` (the first ${int(SESSION_ROWS)} of ${int(traces.length)})` : ''}
      </p>
      <div className="border-t-[1.5px] border-rule" role="table" aria-label="Traces of this session">
        <TraceHead title="Trace" />
        {traces.slice(0, SESSION_ROWS).map((t, i) => (
          <TraceRow key={t.traceId} t={t} re={null} scale={scale} index={i} />
        ))}
      </div>
    </main>
  );
}
