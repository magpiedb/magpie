// The trace list (Paper, "Viewer — Trace list (light / dark)"): the title with the counts, the live switch, the
// search box, the filter chips, the summary strip, the table and "Load 50 more". The search is in the URL.

import { useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { getRouteApi, Link, useNavigate } from '@tanstack/react-router';
import { keepPreviousData, useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { AnimatePresence, m } from 'motion/react';
import { api } from '../lib/api';
import { int } from '../lib/format';
import { matcherOf } from '../lib/highlight';
import { FIELD_LABELS, FIELDS, RANGE_LABELS, narrows, questionOf, settled, timeRange, traceQuery, type Field, type ListSearch, type Range, type Side } from '../lib/search';
import type { GroupRow, TraceList, TraceStats } from '../lib/types';
import { Summary } from '../components/Summary';
import { TraceHead, TraceRow } from '../components/TraceTable';
import { Chevron, Cross, Loading, Problem, SearchIcon } from '../components/ui';

const route = getRouteApi('/');
const PAGE = 50;
/** The characters of a text in a row: what a trace summary keeps (`KEPT_PREVIEW_CHARS`). One more, and each longer text is a read of its span. */
const PREVIEW = 200;
/** With words to mark, a row shows the text around the first match: with 200 characters it was shorter in some rows. */
const PREVIEW_OF_MATCH = 300;
const LIVE_KEY = 'magpie.live';
const LIVE_MS = 5000;

/** The words after a count for a range: "in the last 24 hours". */
function rangeWords(s: ListSearch): string {
  const r = s.range ?? 'all';
  if (r === 'all') return '';
  if (r === 'custom') return ' in this time range';
  return ' in the ' + RANGE_LABELS[r].toLowerCase();
}

function useLive(): [boolean, (on: boolean) => void] {
  const [live, set] = useState(() => {
    try {
      return window.localStorage.getItem(LIVE_KEY) !== 'off';
    } catch {
      return true;
    }
  });
  return [
    live,
    (on) => {
      set(on);
      try {
        window.localStorage.setItem(LIVE_KEY, on ? 'on' : 'off');
      } catch {
        /* this page only */
      }
    },
  ];
}

/** The last search of the list, for the way back from a trace. */
export let lastListSearch: ListSearch = {};

export function TracesPage() {
  const search = route.useSearch();
  const navigate = useNavigate({ from: '/' });
  const [live, setLive] = useLive();
  useEffect(() => {
    lastListSearch = search;
  }, [search]);
  const set = (next: Partial<ListSearch>, replace = false) => navigate({ search: (s: ListSearch) => clean({ ...s, ...next }), replace });
  const refetchInterval = live && search.range !== 'custom' ? LIVE_MS : false;

  const list = useInfiniteQuery({
    queryKey: ['traces', search],
    queryFn: async ({ pageParam, signal }) => {
      const t0 = performance.now();
      const page = await api<TraceList>('/v1/traces/find', { ...traceQuery(search, Date.now()), limit: PAGE, previewChars: matcherOf(search.q) ? PREVIEW_OF_MATCH : PREVIEW, cursor: pageParam }, signal);
      return { ...page, ms: performance.now() - t0 };
    },
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    placeholderData: keepPreviousData,
    refetchInterval,
  });
  // While a new search runs, the list still holds the answer of the previous one (`keepPreviousData`, so the page
  // does not jump): it is marked as old below and gives no count to the new words (review of 4159e69, item 3).
  const old = list.isPlaceholderData;
  // The strip can read up to 100,000 traces (D-ui-4): live, it is asked again when the count of the list changes,
  // and at most once a minute for the moving time window; not every 5 s. A new search asks after its list came.
  const listCount = old ? undefined : list.data?.pages[0]?.count;
  const searchKey = JSON.stringify(search);
  const stats = useQuery({
    queryKey: ['stats', search, listCount],
    // The answer names the search it is of: a new count of the same search is not "a previous search" (N4).
    queryFn: async ({ signal }) => ({ ...(await api<TraceStats>('/v1/traces/stats', { query: traceQuery(search, Date.now()), bars: 49 }, signal)), of: searchKey }),
    enabled: listCount !== undefined,
    placeholderData: keepPreviousData,
    refetchInterval: refetchInterval ? 60_000 : false,
  });
  const narrowed = narrows({ ...search, range: 'all' });
  const inRange = useQuery({
    queryKey: ['range-count', search.range, search.from, search.to],
    queryFn: ({ signal }) => api<TraceList>('/v1/traces/find', { filter: timeRange(search, Date.now()), limit: 0 }, signal),
    enabled: narrowed,
    placeholderData: keepPreviousData,
    refetchInterval,
  });

  const pages = list.data?.pages ?? [];
  const first = pages[0];
  const traces = pages.flatMap((p) => p.traces);
  const count = first?.count;
  const re = useMemo(() => matcherOf(search.q), [search.q]);
  const scale = stats.data?.durationP95Ms ?? Math.max(1, ...traces.map((t) => (t.endedAt ?? t.startedAt) - t.startedAt));

  let subtitle: ReactNode = null;
  if (old) {
    subtitle = 'Searching…';
  } else if (count !== undefined) {
    subtitle = narrowed ? (
      <>
        {int(count)} match your search{inRange.data && !inRange.isPlaceholderData ? `, of ${int(inRange.data.count)}${rangeWords(search)}` : ''}
      </>
    ) : (
      <>
        {int(count)} trace{count === 1 ? '' : 's'}
        {rangeWords(search)}
      </>
    );
  }
  const st = stats.data;
  // Numbers of an earlier search are shown dimmed, under a title that says so; a new count of the same search is not.
  const oldStats = old || (!!stats.data && stats.data.of !== searchKey);
  const summaryTitle = !st
    ? ''
    : oldStats
      ? 'Searching… these numbers are of the previous search'
      : summaryTitleOf(st);
  function summaryTitleOf(st: TraceStats): string {
    return !st
    ? ''
    : !st.complete || st.count === null
      ? // The server read the newest traces up to its cap and did not count the rest (D-ui-9): the count of the list.
        `For the newest ${int(st.scanned)} of the ${int(count ?? st.scanned)} ${narrowed ? 'matching ' : ''}traces`
      : narrowed
        ? `For the ${int(st.count)} matching trace${st.count === 1 ? '' : 's'}`
        : `For ${st.count === 1 ? 'the' : `all ${int(st.count)}`} trace${st.count === 1 ? '' : 's'}${rangeWords(search)}`;
  }
  // `count` of an old answer is not the store of the new search (N3).
  const emptyStore = count === 0 && !narrows(search) && !old;

  return (
    <main className="flex flex-col px-8 pt-11 pb-8">
      <div className="flex flex-wrap items-end justify-between gap-4 pb-6">
        <div className="flex flex-wrap items-baseline gap-x-4 gap-y-1">
          <h1 className="font-display text-[44px] leading-[48px] font-extrabold tracking-[-0.03em]">Traces</h1>
          <p className="text-[15px] leading-[18px] text-muted" data-testid="list-subtitle">
            {subtitle}
          </p>
        </div>
        <LiveSwitch live={live} onChange={setLive} disabled={search.range === 'custom'} />
      </div>
      <SearchBox value={search.q ?? ''} side={search.in} onSubmit={(q, side, replace) => set({ q: q || undefined, in: side }, replace)} count={old ? undefined : count} ms={old ? undefined : first?.ms} />
      <Chips search={search} set={set}>
        {canAskWhy(search, oldStats ? undefined : st) ? (
          <Link to="/why" search={questionOf(search)} className="flex h-[30px] items-center rounded-lg border border-edge px-3 text-[13px] leading-4 font-semibold hover:bg-press sm:ml-auto" data-testid="why">
            Why did it break?
          </Link>
        ) : null}
      </Chips>
      {stats.isError ? (
        <div className="pt-6">
          <Problem error={stats.error} />
        </div>
      ) : st && st.scanned > 0 && !list.isError ? (
        <div className={oldStats ? 'opacity-40' : undefined} data-stale={oldStats || undefined} aria-busy={oldStats || undefined}>
          <Summary stats={st} title={summaryTitle} endsNow={!!search.range && search.range !== 'all' && search.range !== 'custom'} />
        </div>
      ) : (
        <div className="h-9" />
      )}
      {list.isError ? (
        <Problem error={list.error} />
      ) : !first ? (
        <Loading />
      ) : emptyStore ? (
        <EmptyStore />
      ) : (
        <div className={`border-t-[1.5px] border-rule ${old ? 'opacity-40' : ''}`} role="table" aria-label="Traces" data-stale={old || undefined} aria-busy={old || undefined}>
          {old ? (
            <p className="border-b border-line px-1 py-2 text-[13px] text-ink" role="status">
              Searching… the rows below are of the previous search.
            </p>
          ) : null}
          <TraceHead />
          {traces.length ? (
            traces.map((t, i) => <TraceRow key={t.traceId} t={t} re={re} scale={scale} search={search.q} side={search.in} index={i % PAGE} deep={!old} />)
          ) : (
            <p className="border-b border-line px-1 py-6 text-[13px] text-muted">No trace matches.</p>
          )}
        </div>
      )}
      {first && !emptyStore && !old ? (
        <div className="flex items-center justify-between pt-5">
          <p className="text-[13px] leading-4 text-muted" data-testid="showing">
            Showing {int(traces.length)} of {int(count)} · newest first
          </p>
          {list.hasNextPage ? (
            <button
              type="button"
              onClick={() => list.fetchNextPage()}
              disabled={list.isFetchingNextPage}
              className="flex h-[34px] items-center rounded-lg border border-edge px-3.5 text-[13px] leading-4 font-medium hover:bg-press disabled:opacity-60"
            >
              {list.isFetchingNextPage ? 'Loading…' : `Load ${int(Math.min(PAGE, (count ?? 0) - traces.length))} more`}
            </button>
          ) : null}
        </div>
      ) : null}
    </main>
  );
}

/**
 * True when "Why did it break?" has an answer to give for this search: it has failed runs (or older ones that the
 * strip did not read can have), and it is not a search for one run.
 */
export function canAskWhy(search: ListSearch, st: TraceStats | undefined): boolean {
  return !!st && (st.failed > 0 || (st.scanned > 0 && !st.complete)) && !traceQuery(search, 0).filter?.traceId;
}

/** Drops empty values, so the URL holds only what is set. */
function clean(s: ListSearch): ListSearch {
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(s)) {
    if (v === undefined || v === '' || v === false || (k === 'range' && v === 'all')) continue;
    out[k] = v;
  }
  return out as ListSearch;
}

function LiveSwitch({ live, onChange, disabled }: { live: boolean; onChange: (on: boolean) => void; disabled: boolean }) {
  const on = live && !disabled;
  return (
    <button
      type="button"
      onClick={() => onChange(!live)}
      disabled={disabled}
      aria-pressed={on}
      className="flex items-center gap-2 rounded-full py-1 text-[13px] leading-4 text-muted hover:text-ink disabled:opacity-60"
      title={disabled ? 'A fixed time range does not change' : on ? 'Click to stop' : 'Click to load new traces every 5 seconds'}
      data-testid="live"
    >
      <span className="relative flex h-2 w-2">
        {on ? <m.span className="absolute inset-0 rounded-full bg-ink" animate={{ scale: [1, 2.2], opacity: [0.35, 0] }} transition={{ duration: 1.6, repeat: Infinity, ease: 'easeOut' }} /> : null}
        <span className={`relative h-2 w-2 rounded-full ${on ? 'bg-ink' : 'border border-muted'}`} />
      </span>
      {on ? 'Live · checks for new traces every 5 s' : 'Live is off'}
    </button>
  );
}

// ---- the search box ----

/** The parts of a search text with their color: `AND` and the key of `key:value` are muted. */
function colored(q: string): ReactNode[] {
  const out: ReactNode[] = [];
  let i = 0;
  for (const m of q.matchAll(/(?:([A-Za-z]+:)("[^"]*"?|\S*))|"[^"]*"?|\S+|\s+/g)) {
    const t = m[0];
    if (t === 'AND') out.push(<span key={i++} className="text-muted">{t}</span>);
    else if (m[1] && (FIELDS as readonly string[]).concat(['is', 'environment', 'userid', 'sessionid', 'traceid']).includes(m[1].slice(0, -1).toLowerCase()))
      out.push(
        <span key={i++}>
          <span className="text-muted">{m[1]}</span>
          {m[2]}
        </span>,
      );
    else out.push(<span key={i++}>{t}</span>);
  }
  return out;
}

/** The pause after the last key before the list follows the box (D-ui-10). Enter searches at once. */
export const TYPE_PAUSE_MS = 300;

function SearchBox({ value, side, onSubmit, count, ms }: { value: string; side?: Side; onSubmit: (q: string, side: Side | undefined, replace: boolean) => void; count?: number; ms?: number }) {
  const [draft, setDraft] = useState(value);
  const input = useRef<HTMLInputElement>(null);
  const mirror = useRef<HTMLDivElement>(null);
  // The text this box last sent. The URL coming back with it must not overwrite the box: the user may have typed on
  // (a space, the next word) while it was on its way. Any other value (a chip, Back, a link) is shown.
  const sent = useRef(value);
  const sentSide = useRef(side);
  // True while a run of typing has put a search in the history: the next ones replace it, so Back skips `k`, `ke`.
  const typing = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => {
    if (value === sent.current && side === sentSide.current) return;
    // Another search (Back, a chip, a link): a search still waiting for the pause would undo it.
    clearTimeout(timer.current);
    sent.current = value;
    sentSide.current = side;
    typing.current = false;
    setDraft(value);
  }, [value, side]);
  useEffect(() => () => clearTimeout(timer.current), []);
  /** Sends the text, unless it is the search already shown; true when it sent. */
  const send = (q: string) => {
    const t = q.trim();
    if (t === sent.current.trim()) return false;
    sent.current = t;
    onSubmit(t, sentSide.current, typing.current);
    return true;
  };
  /** Another side: one search with the words in the box (the shown ones while they are half typed), and a step of Back. */
  const pick = (next: Side | undefined) => {
    clearTimeout(timer.current);
    if (settled(draft)) sent.current = draft.trim();
    sentSide.current = next;
    typing.current = false;
    onSubmit(sent.current, next, false);
  };
  const type = (q: string) => {
    setDraft(q);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      // Only a search that was sent makes the next ones of the run replace it: a pause that sent nothing (a space
      // after the shown search) must not let the next search take the place of the shown one in the history.
      if (settled(q) && send(q)) typing.current = true;
    }, TYPE_PAUSE_MS);
  };
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (e.key === '/' && !e.metaKey && !e.ctrlKey && !(t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)))) {
        e.preventDefault();
        input.current?.focus();
        input.current?.select();
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, []);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    clearTimeout(timer.current);
    send(draft);
    typing.current = false;
  };
  return (
    <form role="search" onSubmit={submit} className="flex shrink-0 flex-col gap-2 sm:flex-row">
      <div className="flex h-[52px] min-w-0 shrink-0 items-center gap-3.5 rounded-[10px] border-[1.5px] border-edge px-[18px] sm:flex-1">
        <SearchIcon />
        <div className="relative h-[18px] min-w-0 flex-1">
          <div ref={mirror} aria-hidden="true" className="pointer-events-none absolute inset-0 overflow-hidden font-mono text-[14px] leading-[18px] whitespace-pre text-ink">
            {draft ? colored(draft) : <span className="text-muted">refund policy, "exact phrase", refu*, model:gpt-4o, is:error</span>}
          </div>
          <input
            ref={input}
            type="search"
            value={draft}
            onChange={(e) => type(e.target.value)}
            onScroll={(e) => {
              if (mirror.current) mirror.current.scrollLeft = e.currentTarget.scrollLeft;
            }}
            onKeyUp={(e) => {
              if (mirror.current) mirror.current.scrollLeft = e.currentTarget.scrollLeft;
            }}
            aria-label="Search prompts and answers"
            autoComplete="off"
            spellCheck={false}
            className="relative block h-[18px] w-full bg-transparent font-mono text-[14px] leading-[18px] text-transparent caret-ink outline-none selection:bg-hit selection:text-hit-ink [&::-webkit-search-cancel-button]:hidden"
            data-testid="search"
          />
        </div>
        {count !== undefined && ms !== undefined ? (
          <span className="shrink-0 font-mono text-[12px] leading-4 text-muted max-sm:hidden" title="From the request to the answer, measured in this browser (with the network)" data-testid="search-time">
            {int(count)} trace{count === 1 ? '' : 's'} in {int(ms)} ms
          </span>
        ) : null}
        <kbd className="shrink-0 max-sm:hidden rounded-[5px] border border-line-2 px-[7px] py-[3px] font-mono text-[11px] leading-[14px] text-muted" title="Press / to search">
          /
        </kbd>
      </div>
      <div className="relative shrink-0">
        <select
          value={side ?? 'both'}
          onChange={(e) => pick(e.target.value === 'both' ? undefined : (e.target.value as Side))}
          aria-label="Search in"
          title="Where the words must be: in the input or the output, or in one of them only"
          className="h-11 w-full appearance-none rounded-[10px] border-[1.5px] border-edge bg-ground pr-9 pl-[18px] text-[14px] leading-[18px] font-medium sm:h-[52px]"
          data-testid="search-in"
        >
          <option value="both">Both</option>
          <option value="input">Input only</option>
          <option value="output">Output only</option>
        </select>
        <span className="pointer-events-none absolute inset-y-0 right-4 flex items-center">
          <Chevron className="stroke-ink" />
        </span>
      </div>
    </form>
  );
}

// ---- the chips ----

function Popover({ open, onClose, children, label }: { open: boolean; onClose: () => void; children: ReactNode; label: string }) {
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const down = (e: MouseEvent) => {
      if (box.current && !box.current.contains(e.target as Node)) onClose();
    };
    const key = (e: KeyboardEvent) => e.key === 'Escape' && onClose();
    const t = setTimeout(() => window.addEventListener('mousedown', down));
    window.addEventListener('keydown', key);
    return () => {
      clearTimeout(t);
      window.removeEventListener('mousedown', down);
      window.removeEventListener('keydown', key);
    };
  }, [open, onClose]);
  return (
    <AnimatePresence>
      {open ? (
        <m.div
          ref={box}
          role="dialog"
          aria-label={label}
          initial={{ opacity: 0, y: -4 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -4 }}
          transition={{ duration: 0.12 }}
          className="absolute top-[38px] left-0 z-20 min-w-[240px] rounded-xl border border-line-2 bg-ground p-2 shadow-[0_8px_30px_rgb(0_0_0/0.12)]"
        >
          {children}
        </m.div>
      ) : null}
    </AnimatePresence>
  );
}

const chip = 'flex h-[30px] items-center gap-1.5 rounded-full text-[13px] leading-4';

function Chips({ search, set, children }: { search: ListSearch; set: (s: Partial<ListSearch>) => void; children?: ReactNode }) {
  const [rangeOpen, setRangeOpen] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const range = search.range ?? 'all';
  const set_ = FIELDS.filter((f) => search[f]);
  return (
    <div className="flex flex-wrap items-center gap-2 pt-3.5" data-testid="chips">
      <div className="relative">
        <button type="button" className={`${chip} border border-line-2 px-3 font-medium hover:bg-press`} onClick={() => setRangeOpen((o) => !o)} aria-expanded={rangeOpen} data-testid="range">
          {RANGE_LABELS[range]}
          <Chevron />
        </button>
        <Popover open={rangeOpen} onClose={() => setRangeOpen(false)} label="Time range">
          <RangeMenu
            search={search}
            onPick={(r, from, to) => {
              set({ range: r, from: r === 'custom' ? from : undefined, to: r === 'custom' ? to : undefined });
              setRangeOpen(false);
            }}
          />
        </Popover>
      </div>
      {range === 'custom' ? (
        <span className="font-mono text-[12px] text-muted">
          {search.from?.replace('T', ' ') || '…'} → {search.to?.replace('T', ' ') || '…'}
        </span>
      ) : null}
      {set_.map((f) => (
        <span key={f} className={`${chip} bg-chip pr-2.5 pl-3`} data-testid={`chip-${f}`}>
          <span className="text-chip-label">{FIELD_LABELS[f]}</span>
          <span className="max-w-[280px] truncate font-medium text-chip-ink">{search[f]}</span>
          <button type="button" aria-label={`Remove the ${FIELD_LABELS[f]} filter`} className="rounded-full p-0.5" onClick={() => set({ [f]: undefined })}>
            <Cross />
          </button>
        </span>
      ))}
      {search.errors ? (
        <span className={`${chip} bg-chip pr-2.5 pl-3`} data-testid="chip-errors">
          <span className="font-medium text-chip-ink">failed only</span>
          <button type="button" aria-label="Remove the failed-only filter" className="rounded-full p-0.5" onClick={() => set({ errors: undefined })}>
            <Cross />
          </button>
        </span>
      ) : null}
      <div className="relative">
        <button type="button" className={`${chip} border border-dashed border-line-strong px-3 font-medium text-muted hover:text-ink`} onClick={() => setAddOpen((o) => !o)} aria-expanded={addOpen} data-testid="add-filter">
          + Filter
        </button>
        <Popover open={addOpen} onClose={() => setAddOpen(false)} label="Add a filter">
          <AddFilter
            onAdd={(f, v) => {
              set(f === 'errors' ? { errors: true } : { [f]: v });
              setAddOpen(false);
            }}
          />
        </Popover>
      </div>
      {children}
    </div>
  );
}

function RangeMenu({ search, onPick }: { search: ListSearch; onPick: (r: Range, from?: string, to?: string) => void }) {
  const [from, setFrom] = useState(search.from ?? '');
  const [to, setTo] = useState(search.to ?? '');
  const current = search.range ?? 'all';
  return (
    <div className="flex flex-col">
      {(['all', '15m', '1h', '24h', '7d', '30d'] as Range[]).map((r) => (
        <button key={r} type="button" onClick={() => onPick(r)} className={`rounded-md px-3 py-2 text-left text-[13px] hover:bg-press ${r === current ? 'font-semibold' : ''}`}>
          {RANGE_LABELS[r]}
        </button>
      ))}
      <form
        className="mt-1 flex flex-col gap-2 border-t border-line px-3 pt-3 pb-1"
        onSubmit={(e) => {
          e.preventDefault();
          onPick('custom', from || undefined, to || undefined);
        }}
      >
        <label className="flex items-center justify-between gap-2 text-[12px] text-muted">
          From
          <input type="datetime-local" value={from} onChange={(e) => setFrom(e.target.value)} className="rounded border border-line-2 bg-ground px-1.5 py-1 font-mono text-[12px] text-ink" />
        </label>
        <label className="flex items-center justify-between gap-2 text-[12px] text-muted">
          To
          <input type="datetime-local" value={to} onChange={(e) => setTo(e.target.value)} className="rounded border border-line-2 bg-ground px-1.5 py-1 font-mono text-[12px] text-ink" />
        </label>
        <button type="submit" className="self-end rounded-md bg-chip px-3 py-1.5 text-[12px] font-medium text-chip-ink">
          Use this range
        </button>
      </form>
    </div>
  );
}

/** The model names of the store, for the suggestions of the model filter. */
function useModelNames(enabled: boolean) {
  return useQuery({
    queryKey: ['model-names'],
    queryFn: ({ signal }) => api<{ rows: GroupRow[] }>('/v1/aggregate', { groupBy: { field: 'model' } }, signal),
    select: (d) => d.rows.filter((r) => typeof r.key === 'string').map((r) => r.key as string),
    enabled,
    staleTime: 60_000,
  });
}

function AddFilter({ onAdd }: { onAdd: (f: Field | 'errors', v: string) => void }) {
  const [field, setField] = useState<Field | 'errors'>('model');
  const [value, setValue] = useState('');
  const models = useModelNames(field === 'model');
  return (
    <form
      className="flex w-[300px] flex-col gap-2 p-1"
      onSubmit={(e) => {
        e.preventDefault();
        if (field === 'errors' || value.trim()) onAdd(field, value.trim());
      }}
    >
      <select value={field} onChange={(e) => setField(e.target.value as Field | 'errors')} aria-label="Field" className="h-8 rounded-md border border-line-2 bg-ground px-2 text-[13px]" data-testid="filter-field">
        {FIELDS.map((f) => (
          <option key={f} value={f}>
            {FIELD_LABELS[f]}
          </option>
        ))}
        <option value="errors">failed only</option>
      </select>
      {field !== 'errors' ? (
        <>
          <input
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder={field === 'model' ? 'gpt-4o' : FIELD_LABELS[field]}
            aria-label="Value"
            list={field === 'model' ? 'model-names' : undefined}
            autoComplete="off"
            className="h-8 rounded-md border border-line-2 bg-ground px-2 font-mono text-[13px]"
            data-testid="filter-value"
          />
          <datalist id="model-names">{models.data?.map((m) => <option key={m} value={m} />)}</datalist>
        </>
      ) : null}
      <button type="submit" className="h-8 rounded-md bg-chip text-[13px] font-medium text-chip-ink">
        Add
      </button>
    </form>
  );
}

/** A store with no trace: how to send some (as the viewer before). */
function EmptyStore() {
  const origin = window.location.origin;
  return (
    <section className="flex flex-col gap-3 border-t-[1.5px] border-rule pt-8" data-testid="empty-store">
      <h2 className="font-display text-[26px] leading-[30px] font-extrabold tracking-[-0.02em]">No traces yet</h2>
      <p className="text-[14px] leading-[23px]">Point any OpenTelemetry SDK at this server:</p>
      <pre className="rounded-md bg-code px-3.5 py-3 font-mono text-[12px] leading-5 whitespace-pre-wrap">{`OTEL_EXPORTER_OTLP_ENDPOINT=${origin}\nOTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf`}</pre>
      <p className="text-[13px] leading-5 text-muted">Or import old traces: magpie-server import --dir &lt;store&gt; --format magpie|otlp|langsmith &lt;file&gt;. New spans show up about 0.5 s after they arrive.</p>
    </section>
  );
}
