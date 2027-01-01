// The selected span (Paper, "Viewer — Trace detail", right panel): its kind and name, model, duration, tokens and
// cost; Copy JSON and Open in new tab; the tabs Messages, Raw and Attributes (and Events and Scores when it has
// them); and a search inside the span with next and previous. Every value is text.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { api, enc } from '../lib/api';
import { dash, dateTime, dollars, duration, int, took, words } from '../lib/format';
import { matcherOf, ranges, type Range } from '../lib/highlight';
import { flatten, looksLikeData, messages, roleLabel } from '../lib/messages';
import type { Side } from '../lib/search';
import type { Score, Span, SpanEvent } from '../lib/types';
import { Chevron, CopyButton, Cross, Highlight, Loading, Problem, SearchIcon } from './ui';

export function useSpan(traceId: string, spanId: string | null) {
  return useQuery({
    queryKey: ['span', traceId, spanId],
    queryFn: ({ signal }) => api<Span>(`/v1/traces/${enc(traceId)}/spans/${enc(spanId!)}`, undefined, signal),
    enabled: !!spanId,
    staleTime: 30_000,
  });
}

const KINDS: Record<string, string> = { model_generation: 'Model call', tool_call: 'Tool', agent_run: 'Agent run' };

/** A block of text in a tab: what it is, and how it looks. */
interface Block {
  id: string;
  label: string;
  sub?: string;
  text: string;
  code: boolean;
  side?: Side;
  tone?: 'fail' | 'strong';
}

/** The text of a span that the search of the tree counts: its input and its output (as the Messages tab shows), or the side of the search alone. */
export function spanText(s: Span, side?: Side): string {
  if (side) return s[side] ?? '';
  return `${s.input ?? ''}\n${s.output ?? ''}`;
}

function messageBlocks(s: Span): Block[] {
  const out: Block[] = [];
  if (s.error || s.status === 'error') out.push({ id: 'error', label: 'Error', text: s.error || 'The span failed (status error), with no message.', code: true, tone: 'fail' });
  const tool = s.kind === 'tool_call';
  messages(s.input).forEach((m, i) => {
    out.push({ id: `in${i}`, label: roleLabel(m.role, 'Input'), sub: tool && i === 0 ? s.name : undefined, text: m.text, code: tool || looksLikeData(m.text), side: 'input' });
  });
  const answer = messages(s.output);
  answer.forEach((m, i) => {
    const last = i === answer.length - 1;
    const isModel = s.kind === 'model_generation';
    const label = m.role === 'assistant' || (m.role === null && isModel) ? 'Answer' : roleLabel(m.role, 'Output');
    out.push({
      id: `out${i}`,
      label,
      sub: last && s.outputTokens ? `${int(s.outputTokens)} tok` : undefined,
      text: m.text,
      code: tool || looksLikeData(m.text),
      side: 'output',
      tone: last ? 'strong' : undefined,
    });
  });
  return out;
}

function spanFields(s: Span): [string, ReactNode][] {
  const rows: [string, ReactNode][] = [
    ['span id', s.spanId],
    ['parent', s.parentSpanId ?? dash],
    ['trace id', s.traceId],
    ['kind', s.kind],
    ['status', s.status ?? dash],
    ['started', `${dateTime(s.startedAt)}.${String(new Date(s.startedAt).getMilliseconds()).padStart(3, '0')}`],
    ['duration', took(s.startedAt, s.endedAt)],
  ];
  if (s.model) rows.push(['model', s.model]);
  if (s.timeToFirstTokenMs != null) rows.push(['first token', duration(s.timeToFirstTokenMs)]);
  if (s.inputTokens || s.outputTokens) rows.push(['tokens', `${int(s.inputTokens)} in · ${int(s.outputTokens)} out`]);
  const parts = [s.cacheReadTokens && `${int(s.cacheReadTokens)} cache read`, s.cacheWriteTokens && `${int(s.cacheWriteTokens)} cache write`, s.reasoningTokens && `${int(s.reasoningTokens)} reasoning`].filter(Boolean);
  if (parts.length) rows.push(['token parts', parts.join(' · ')]);
  if (s.cost != null) rows.push(['cost', `${dollars(s.cost)}${s.costComputed ? ' (computed from the price table)' : ''}`]);
  if (s.inputCost != null || s.outputCost != null) rows.push(['cost parts', `${dollars(s.inputCost)} in · ${dollars(s.outputCost)} out`]);
  if (s.userId) rows.push(['user', s.userId]);
  if (s.sessionId)
    rows.push([
      'session',
      <Link key="s" to="/session/$sessionId" params={{ sessionId: s.sessionId }} className="underline">
        {s.sessionId}
      </Link>,
    ]);
  if (s.service) rows.push(['service', s.service]);
  if (s.environment) rows.push(['environment', s.environment]);
  if (s.tags?.length) rows.push(['tags', s.tags.join(', ')]);
  return rows;
}

type Tab = 'messages' | 'raw' | 'attributes' | 'events' | 'scores';

/** The first text part of a search, as the find box of a span starts with it ("refund policy"). */
function findText(q: string | undefined): string {
  return (q ?? '')
    .replace(/(?:^|\s)[A-Za-z]+:("[^"]*"|\S+)/g, ' ')
    .replace(/\bAND\b/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

/**
 * The places of the find box in a block. With a side, only in the input or only in the output: the messages of that
 * side, and its value in the raw JSON (one line, 2 spaces in: a line end inside a value is written as \\n).
 */
function blockHits(b: Block, re: RegExp | null, side: Side | undefined): Range[] {
  if (!side || b.side === side) return ranges(b.text, re);
  if (b.id !== 'raw') return [];
  const key = `\n  "${side}": `;
  const at = b.text.indexOf(key);
  if (at < 0) return [];
  const from = at + key.length;
  return ranges(b.text.slice(from, b.text.indexOf('\n', from)), re).map(([s, e]) => [s + from, e + from]);
}

/** Long texts start folded at this many characters. */
const FOLD = 1400;

export function SpanDetail({ traceId, spanId, q, side, scores }: { traceId: string; spanId: string; q?: string; side?: Side; scores: Score[] }) {
  const span = useSpan(traceId, spanId);
  const [tab, setTab] = useState<Tab>('messages');
  const [find, setFind] = useState(() => findText(q));
  // The side of the search, until the user takes it off to find in the whole span.
  const [only, setOnly] = useState(side);
  const [current, setCurrent] = useState(0);
  const [open, setOpen] = useState<Set<string>>(new Set());
  const body = useRef<HTMLDivElement>(null);
  // The line under the selected tab slides to it in CSS (a layout animation of Motion would need its largest part).
  const tabBox = useRef<HTMLDivElement>(null);
  const [line, setLine] = useState<{ left: number; width: number } | null>(null);
  useEffect(() => {
    setFind(findText(q));
    setOnly(side);
  }, [q, side]);
  useEffect(() => {
    setOpen(new Set());
    setCurrent(0);
  }, [spanId]);

  const s = span.data;
  const re = useMemo(() => matcherOf(find), [find]);
  const events: SpanEvent[] = useMemo(() => (!s?.events ? [] : Array.isArray(s.events) ? s.events : [s.events]), [s]);
  const attrs = useMemo(() => (s ? flatten(s.attributes) : []), [s]);

  // The texts of the tab in order, each with its hits: the hit numbers of "2 of 3" run over all of them.
  const blocks: Block[] = useMemo(() => {
    if (!s) return [];
    if (tab === 'messages') return messageBlocks(s);
    if (tab === 'raw') return [{ id: 'raw', label: '', text: JSON.stringify(s, null, 2), code: true }];
    if (tab === 'attributes') return attrs.map(([k, v]) => ({ id: `a:${k}`, label: k, text: v, code: true }));
    if (tab === 'events') return events.map((e, i) => ({ id: `e${i}`, label: e?.name ?? 'event', sub: e?.time ? dateTime(e.time) : undefined, text: e?.attributes ? JSON.stringify(e.attributes, null, 2) : '', code: true }));
    return [];
  }, [s, tab, attrs, events]);
  const hits: Range[][] = useMemo(() => blocks.map((b) => blockHits(b, re, only)), [blocks, re, only]);
  const total = hits.reduce((n, h) => n + h.length, 0);
  const firsts = useMemo(() => hits.reduce<number[]>((acc, _h, i) => [...acc, i ? acc[i - 1] + hits[i - 1].length : 0], []), [hits]);
  const cur = total ? Math.min(current, total - 1) : -1;

  // Open a folded block that holds the current hit, and bring the hit into view.
  useEffect(() => {
    if (cur < 0) return;
    const i = firsts.findIndex((f, k) => cur >= f && cur < f + hits[k].length);
    const b = blocks[i];
    if (b && b.text.length > FOLD && !open.has(b.id)) {
      const pos = hits[i][cur - firsts[i]][0];
      if (pos > FOLD) setOpen((o) => new Set(o).add(b.id));
    }
    requestAnimationFrame(() => body.current?.querySelector(`mark[data-hit="${cur}"]`)?.scrollIntoView({ block: 'center', behavior: 'smooth' }));
  }, [cur, blocks, hits, firsts, open]);

  useLayoutEffect(() => {
    const box = tabBox.current;
    if (!box) return;
    const measure = () => {
      const b = box.querySelector<HTMLElement>('[aria-selected="true"]');
      if (b) setLine((l) => (l && l.left === b.offsetLeft && l.width === b.offsetWidth ? l : { left: b.offsetLeft, width: b.offsetWidth }));
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(box);
    return () => ro.disconnect();
  });

  if (span.isError) return <Problem error={span.error} />;
  if (!s) return <Loading />;

  const step = (d: number) => total && setCurrent((c) => (((Math.min(c, total - 1) + d) % total) + total) % total);
  const tabs: [Tab, string, number | null][] = [
    ['messages', 'Messages', null],
    ['raw', 'Raw', null],
    ['attributes', 'Attributes', attrs.length],
  ];
  if (events.length) tabs.push(['events', 'Events', events.length]);
  if (scores.length) tabs.push(['scores', 'Scores', scores.length]);

  return (
    <div className="flex flex-col" data-testid="span-detail">
      <div className="flex items-start justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-2">
          <p className="text-[13px] leading-4 font-semibold text-muted">{KINDS[s.kind] ?? s.kind}</p>
          <h2 className="truncate font-display text-[26px] leading-[30px] font-extrabold tracking-[-0.02em]" data-testid="span-name">
            {s.name || '(no name)'}
          </h2>
          <p className="flex flex-wrap items-center gap-x-[18px] gap-y-1 pt-0.5 font-mono text-[12px] leading-4 text-muted">
            {s.model ? <span className="text-ink">{s.model}</span> : null}
            <span className={s.error || s.status === 'error' ? 'text-fail' : ''}>{took(s.startedAt, s.endedAt)}</span>
            {s.inputTokens || s.outputTokens ? (
              <span>
                {int(s.inputTokens)} in · {int(s.outputTokens)} out
              </span>
            ) : null}
            {s.cost != null ? (
              <span className="border-b border-dashed border-ink pb-px text-ink" title={s.costComputed ? 'Computed by the server from its price table (--prices)' : 'As the span sent it'}>
                {dollars(s.cost)}
              </span>
            ) : null}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-2">
          <CopyButton label="Copy JSON" text={() => JSON.stringify(s, null, 2)} />
          <Link
            to="/trace/$traceId"
            params={{ traceId }}
            search={{ span: spanId, q, in: side }}
            target="_blank"
            rel="noopener noreferrer"
            className="flex h-8 items-center rounded-lg border border-line-2 px-3 text-[13px] font-medium hover:bg-press"
          >
            Open in new tab
          </Link>
        </div>
      </div>

      <div className="flex flex-wrap items-end justify-between gap-3 border-b border-line pt-[22px]">
        <div ref={tabBox} className="relative flex items-end gap-6" role="tablist">
          {tabs.map(([id, label, n]) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={tab === id}
              onClick={() => {
                setTab(id);
                setCurrent(0);
              }}
              className={`relative flex gap-1.5 pb-[13px] text-[14px] leading-[18px] ${tab === id ? 'font-semibold text-ink' : 'font-medium text-muted hover:text-ink'}`}
              data-testid={`tab-${id}`}
            >
              {label}
              {n !== null ? <span className="font-mono text-[12px] leading-4 font-normal text-muted">{n}</span> : null}
            </button>
          ))}
          {line ? <span aria-hidden="true" className="absolute bottom-[-1px] h-0.5 bg-ink transition-[left,width] duration-200 ease-out motion-reduce:transition-none" style={{ left: line.left, width: line.width }} /> : null}
        </div>
        {tab !== 'scores' ? (
          <div className={`mb-2 flex h-[34px] ${only ? 'w-[372px] max-w-full' : 'w-[300px] shrink-0'} items-center gap-2.5 rounded-lg border border-edge pr-1.5 pl-3`}>
            <SearchIcon size={14} stroke={2} />
            {only ? (
              <button
                type="button"
                onClick={() => {
                  setOnly(undefined);
                  setCurrent(0);
                }}
                aria-label={`Only the ${only}. Find in the whole span`}
                title="Find in the whole span"
                className="flex shrink-0 items-center gap-1 rounded-[5px] bg-chip px-1.5 py-0.5 text-[12px] leading-4 font-medium text-chip-ink"
                data-testid="find-side"
              >
                {only} only
                <Cross />
              </button>
            ) : null}
            <input
              value={find}
              onChange={(e) => {
                setFind(e.target.value);
                setCurrent(0);
              }}
              onKeyDown={(e) => {
                if (e.key === 'Enter') {
                  e.preventDefault();
                  step(e.shiftKey ? -1 : 1);
                }
              }}
              placeholder="Find in this span"
              aria-label="Find in this span"
              spellCheck={false}
              className="min-w-0 flex-1 bg-transparent text-[13px] leading-4 outline-none placeholder:text-muted"
              data-testid="find"
            />
            {find ? (
              <span className="shrink-0 font-mono text-[12px] leading-4 text-muted" data-testid="find-count">
                {total ? `${cur + 1} of ${int(total)}` : '0 of 0'}
              </span>
            ) : null}
            <button type="button" aria-label="Previous hit" onClick={() => step(-1)} className="flex h-6 w-6 items-center justify-center rounded-[5px] hover:bg-press" data-testid="find-prev">
              <Chevron up className="stroke-ink" />
            </button>
            <button type="button" aria-label="Next hit" onClick={() => step(1)} className="flex h-6 w-6 items-center justify-center rounded-[5px] bg-press" data-testid="find-next">
              <Chevron className="stroke-ink" />
            </button>
          </div>
        ) : null}
      </div>

      <div ref={body} role="tabpanel" data-testid={`panel-${tab}`}>
        {tab === 'attributes' ? <Fields rows={spanFields(s)} /> : null}
        {tab === 'scores' ? <ScoreTable scores={scores} /> : null}
        {tab !== 'scores' && blocks.length === 0 ? <p className="py-6 text-[13px] text-muted">{tab === 'messages' ? 'This span has no input and no output.' : tab === 'attributes' ? 'No attributes.' : 'Nothing here.'}</p> : null}
        {blocks.map((b, i) => (
          <BlockView
            key={b.id}
            b={b}
            rs={hits[i]}
            first={firsts[i]}
            current={cur}
            folded={b.text.length > FOLD && !open.has(b.id)}
            onOpen={() => setOpen((o) => new Set(o).add(b.id))}
            last={i === blocks.length - 1}
            bare={tab === 'raw'}
          />
        ))}
      </div>
    </div>
  );
}

function BlockView({ b, rs, first, current, folded, onOpen, last, bare }: { b: Block; rs: Range[]; first: number; current: number; folded: boolean; onOpen: () => void; last: boolean; bare: boolean }) {
  // A folded text shows its start; its hits keep their numbers.
  const text = folded ? b.text.slice(0, FOLD) : b.text;
  const shownRs = folded ? rs.filter(([, e]) => e <= FOLD) : rs;
  const content = (
    <div className={`min-w-0 flex-1 ${b.code ? 'rounded-md bg-code px-3.5 py-3 font-mono text-[12px] leading-5' : 'text-[14px] leading-[23px]'} break-words whitespace-pre-wrap ${b.tone === 'fail' ? 'text-fail' : 'text-ink'}`} data-testid="block-text">
      <Highlight text={text} rs={shownRs} first={first} current={current} />
      {folded ? '…' : null}
    </div>
  );
  // Raw: no label column, but the same fold and the same way to open it (review of 4159e69, item 4).
  if (bare)
    return (
      <div className="flex flex-col gap-2.5 pt-5 pb-7">
        {content}
        {folded ? (
          <button type="button" onClick={onOpen} className="self-start text-[13px] leading-[23px] font-semibold underline decoration-1 underline-offset-2">
            Show all {int(b.text.length)} characters
          </button>
        ) : null}
      </div>
    );
  return (
    <section className={`flex gap-6 ${last ? 'pt-5 pb-7' : 'border-b border-line py-5'}`}>
      <div className="flex w-[84px] shrink-0 flex-col gap-1 pt-[3px]">
        <span className={`text-[13px] leading-4 font-semibold break-words ${b.tone === 'fail' ? 'text-fail' : b.tone === 'strong' ? 'text-ink' : 'text-muted'}`}>{b.label}</span>
        {b.sub ? <span className="font-mono text-[11px] leading-[14px] break-words text-muted">{b.sub}</span> : null}
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-2.5">
        {content}
        {folded ? (
          <button type="button" onClick={onOpen} className="self-start text-[13px] leading-[23px] font-semibold underline decoration-1 underline-offset-2">
            Show all {int(words(b.text))} words
          </button>
        ) : null}
      </div>
    </section>
  );
}

function Fields({ rows }: { rows: [string, ReactNode][] }) {
  return (
    <dl className="grid grid-cols-[132px_minmax(0,1fr)] gap-x-6 gap-y-2 border-b border-line py-5 font-mono text-[12px] leading-5" data-testid="span-fields">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="text-muted">{k}</dt>
          <dd className="break-words">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

export function ScoreTable({ scores }: { scores: Score[] }) {
  if (!scores.length) return <p className="py-4 text-[13px] text-muted">No scores.</p>;
  return (
    <table className="mt-4 w-full text-left text-[13px] leading-5" data-testid="scores">
      <thead className="text-[12px] text-muted">
        <tr>
          {['Name', 'Value', 'Label', 'Source', 'On', 'Comment'].map((h) => (
            <th key={h} className="border-b border-line py-2 pr-4 font-medium">
              {h}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {scores.map((s, i) => (
          <tr key={i} className="border-b border-line">
            <td className="py-2 pr-4">{s.name}</td>
            <td className="py-2 pr-4 font-mono">{s.type === 'category' ? dash : String(s.value ?? dash)}</td>
            <td className="py-2 pr-4">{s.label ?? ''}</td>
            <td className="py-2 pr-4">{s.source ?? ''}</td>
            <td className="py-2 pr-4 font-mono text-[12px]">{s.spanId ? `span ${s.spanId}` : s.sessionId && !s.traceId ? 'session' : 'trace'}</td>
            <td className="py-2 pr-4">{s.comment ?? ''}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
