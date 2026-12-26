// "Why did it break?" (ANU-135; Paper, "B — Two bars"): the failed runs of a search against its good runs. What the
// failed ones had before they failed, and how they fail: a line each, with a bar for each group and the example runs.
// The question is in the URL (#/why?range=24h&service=..): a link to it can be shared, and Back comes back to it.

import { useId, useState, type ReactNode } from 'react';
import { getRouteApi, Link, useNavigate } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { api } from '../lib/api';
import { dateTime, int, started, took } from '../lib/format';
import { questionOf, type WhySearch } from '../lib/search';
import type { DiffStep, TraceDiff, TraceList, TraceRef, WhyAnswer, WhyCount, WhyExample, WhyFact } from '../lib/types';
import { answerTitle, bitsText, clip, countText, emptyText, errorBits, factBits, factKind, filterTexts, labelWidth, markOf, notLookedAt, ordered, rangeText, sampleText, share, SHOWN, whyProblem, whyQuery, type Bit } from '../lib/why';
import { Button } from '../components/ui';

const route = getRouteApi('/why');

export interface WhyPageSearch extends WhySearch {
  /** The fact whose example runs are open: `f0`, `e1`. In the URL, so Back from a run finds it open. */
  open?: string;
}

/** An answer is kept this long: Back from an example run shows it again and asks nothing. */
const KEEP_MS = 5 * 60_000;

/** The columns of the design at 1440 px: 560, 696 and 120. Below 1024 px the bars go under the fact. */
const COLS = 'lg:grid-cols-[560fr_696fr_120px]';

export function WhyPage() {
  const { open, ...question } = route.useSearch() as WhyPageSearch;
  const navigate = useNavigate({ from: '/why' });
  const why = useQuery({
    queryKey: ['why', question],
    // The signal stops the request when the user leaves the page or the question changes.
    queryFn: ({ signal }) => api<WhyAnswer>('/v1/traces/why', whyQuery(question, Date.now()), signal),
    // One question at a time on the server: never ask again without the user.
    retry: false,
    refetchOnReconnect: false,
    staleTime: KEEP_MS,
    gcTime: 2 * KEEP_MS,
  });
  const a = why.data;
  const asking = why.isFetching && !a;
  const range = rangeText(question);
  const [failed, rest] = a ? answerTitle(a, question) : ['', ''];
  const filters = filterTexts(question);
  const toggle = (id: string) => navigate({ search: (s: WhyPageSearch) => ({ ...s, open: s.open === id ? undefined : id }), replace: true, resetScroll: false });

  return (
    <main className="flex flex-col gap-9 px-4 pt-8 pb-10 sm:px-8 sm:pt-12" aria-busy={asking || undefined}>
      <div className="flex flex-wrap items-end justify-between gap-x-10 gap-y-5">
        <div className="flex min-w-0 flex-col gap-2.5">
          <h1 className="font-display text-[34px] leading-[38px] font-extrabold tracking-[-0.03em] sm:text-[46px] sm:leading-[50px]">Why did it break?</h1>
          <p className="text-[15px] leading-[22px] text-muted" role="status" data-testid="why-title">
            {a ? (
              <>
                <Link to="/" search={{ ...questionOf(question), errors: true }} className="hover:text-ink hover:underline" title="Show these runs">
                  {failed}
                </Link>
                {rest}
              </>
            ) : asking ? (
              `Comparing the failed runs with the good ones${range ? `, ${range}` : ''}…`
            ) : (
              range && range[0].toUpperCase() + range.slice(1)
            )}
          </p>
          {filters.length ? (
            <p className="flex min-w-0 flex-wrap gap-x-4 gap-y-1 text-[13px] leading-[18px] text-muted" data-testid="why-filters">
              {filters.map((f) => (
                <span key={f.label} className="min-w-0 [overflow-wrap:anywhere]" title={f.value}>
                  {f.label ? `${f.label} ` : null}
                  <bdi className="font-mono text-ink">{clip(f.value, 120)}</bdi>
                </span>
              ))}
            </p>
          ) : null}
        </div>
        {a && (a.facts.length || a.errors.length) ? (
          <ul className="flex flex-wrap gap-x-6 gap-y-1.5 pb-0.5 text-[13px] leading-[18px]" aria-label="The bars">
            <Key color="bg-fail">failed runs that have it</Key>
            <Key color="bg-good">good runs that have it</Key>
          </ul>
        ) : null}
      </div>
      {a ? <Answer a={a} open={open} toggle={toggle} question={question} /> : asking ? <Waiting /> : <Trouble error={why.error} again={() => why.refetch()} />}
    </main>
  );
}

function Key({ color, children }: { color: string; children: ReactNode }) {
  return (
    <li className="flex items-center gap-2">
      <span className={`h-2 w-[22px] rounded-[2px] ${color}`} aria-hidden="true" />
      {children}
    </li>
  );
}

/** The shape of the answer, empty: nothing moves when it comes. */
function Waiting() {
  return (
    <div aria-hidden="true" data-testid="why-waiting">
      <Head title="Before the failure" wide />
      {[0.82, 0.5, 0.28].map((w) => (
        <div key={w} className={`grid grid-cols-1 gap-y-3 border-b border-line py-[22px] motion-safe:animate-pulse lg:min-h-[92px] lg:items-center lg:py-0 ${COLS}`}>
          <span className="h-[18px] w-[46%] rounded-[3px] bg-track" />
          <span className="flex flex-col gap-2 lg:max-w-[580px]">
            <span className="h-3.5 rounded-[2px] bg-track" style={{ width: `${w * 100}%` }} />
            <span className="h-3.5 w-[3%] rounded-[2px] bg-track" />
          </span>
        </div>
      ))}
    </div>
  );
}

function Trouble({ error, again }: { error: unknown; again: () => void }) {
  const p = whyProblem(error);
  return (
    <div role="alert" className="flex flex-wrap items-center gap-x-5 gap-y-3 border-t-2 border-rule pt-6 text-[15px] leading-[22px]" data-testid="why-problem">
      <span className="min-w-0 [overflow-wrap:anywhere]">{p.text}</span>
      {p.again ? (
        <Button strong onClick={again}>
          Retry
        </Button>
      ) : null}
    </div>
  );
}

function Head({ title, wide = false, id }: { title: string; wide?: boolean; id?: string }) {
  return (
    <div className={`grid min-h-11 grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 border-t-2 border-b border-t-rule border-b-line lg:gap-x-0 ${COLS}`}>
      <h2 id={id} className="text-[15px] leading-5 font-semibold">
        {title}
      </h2>
      {wide ? (
        <>
          <span className="hidden text-[13px] leading-[18px] text-muted lg:block">How many runs have it</span>
          <span className="text-right text-[13px] leading-[18px] text-muted">Example runs</span>
        </>
      ) : null}
    </div>
  );
}

function Answer({ a, open, toggle, question }: { a: WhyAnswer; open?: string; toggle: (id: string) => void; question: WhySearch }) {
  const id = useId();
  const facts = ordered(a.facts);
  // Open from the start when the URL names a fact below the first ones.
  const [all, setAll] = useState(() => facts.findIndex((f) => `f${f.at}` === open) >= SHOWN);
  const shown = all ? facts : facts.slice(0, SHOWN);
  const empty = emptyText(a);
  const compared = a.a.read > 0 && a.b.read > 0;
  // One scale for every bar of the page: what the longest text after a bar leaves.
  const label = Math.max(...[...a.facts.flatMap((f) => [f.a, f.b]), ...a.errors.map((f) => f.a), { with: 0, of: 1 }].map(labelWidth));
  const row = (kind: 'f' | 'e', f: WhyFact, at: number, inside: boolean) => (
    <Row key={at} fact={f} inside={inside} error={kind === 'e'} label={label} open={open === `${kind}${at}`} toggle={() => toggle(`${kind}${at}`)} question={question} />
  );
  return (
    <>
      <section aria-labelledby={`${id}b`}>
        <Head id={`${id}b`} title={a.compared === 'whole' ? 'In the failed runs' : 'Before the failure'} wide={!empty} />
        {empty ? (
          <p className="border-b border-line py-6 text-[15px] leading-[22px]" data-testid="why-empty">
            {empty}
          </p>
        ) : (
          <ol aria-labelledby={`${id}b`} data-testid="why-facts">
            {shown.map((f) => row('f', f.fact, f.at, f.inside))}
          </ol>
        )}
        {facts.length > shown.length ? (
          <div className="pt-4">
            <Button onClick={() => setAll(true)}>Show {facts.length - shown.length} more</Button>
          </div>
        ) : null}
      </section>
      {a.errors.length ? (
        <section aria-labelledby={`${id}h`}>
          <Head id={`${id}h`} title="How they fail" />
          <ol aria-labelledby={`${id}h`} data-testid="why-errors">
            {a.errors.map((f, i) => row('e', f, i, false))}
          </ol>
        </section>
      ) : null}
      <Foot a={a} done={compared && shown.length === facts.length} />
    </>
  );
}

/** What the answer stands on. "Nothing else" only when the answer says so and every fact is on the page. */
function Foot({ a, done }: { a: WhyAnswer; done: boolean }) {
  const sample = sampleText(a);
  const left = notLookedAt(a);
  const more = [left.length ? `${int(left.length)} thing${left.length === 1 ? '' : 's'} not looked at` : '', a.notes.length ? `${int(a.notes.length)} note${a.notes.length === 1 ? '' : 's'}` : ''].filter(Boolean);
  const lines = [...left, ...a.notes];
  return (
    <footer className="flex flex-col justify-between gap-x-10 gap-y-3 text-[13px] leading-5 text-muted sm:flex-row sm:items-start" data-testid="why-foot">
      <div className="flex min-w-0 flex-col gap-1">
        {done && a.nothingElse && a.facts.length ? <p>Nothing else separates these runs.</p> : null}
        {sample ? <p data-testid="why-sample">{sample}</p> : null}
        {lines.length ? (
          <details data-testid="why-more">
            <summary className="w-fit cursor-pointer underline decoration-line-strong underline-offset-2 hover:text-ink">{more.join(', ')}</summary>
            <ul className="flex max-w-[720px] flex-col gap-1 pt-2">
              {lines.some((l) => /\b[AB]\b/.test(l)) ? <li>A: the failed runs. B: the good runs.</li> : null}
              {lines.map((l, i) => (
                <li key={i} className="[overflow-wrap:anywhere]">
                  {l}
                </li>
              ))}
            </ul>
          </details>
        ) : null}
      </div>
      <p className="shrink-0">This shows what goes together, not a proof.</p>
    </footer>
  );
}

// ---- a fact ----

/** A fact in words: the found words in yellow, the names strong. `bdi`: a right-to-left word moves nothing else. */
function Words({ bits }: { bits: Bit[] }) {
  // The words between two yellow boxes are one line of text with plain spaces.
  const groups: (Bit | Bit[])[] = [];
  for (const b of bits) {
    const last = groups.at(-1);
    if (b.as === 'found') groups.push(b);
    else if (Array.isArray(last)) last.push(b);
    else groups.push([b]);
  }
  return (
    <span className="flex min-w-0 flex-wrap items-start gap-x-2 gap-y-1 [overflow-wrap:anywhere]">
      {groups.map((g, i) =>
        Array.isArray(g) ? (
          <span key={i} className="min-w-0">
            {g.map((b, k) => (
              <span key={k} className={b.as === 'name' ? 'font-semibold' : 'font-normal'}>
                {k ? ' ' : null}
                <bdi>{b.text}</bdi>
              </span>
            ))}
          </span>
        ) : (
          <bdi key={i} className="min-w-0 rounded-[3px] bg-hit px-1.5 font-semibold text-hit-ink">
            {g.text}
          </bdi>
        ),
      )}
    </span>
  );
}

function Row({ fact, inside, error, label, open, toggle, question }: { fact: WhyFact; inside: boolean; error: boolean; label: number; open: boolean; toggle: () => void; question: WhySearch }) {
  const id = useId();
  const fail = error ? errorBits(fact) : undefined;
  const bits = fail?.step ?? factBits(fact);
  const n = fact.examples.length;
  return (
    <li className="border-b border-line" data-testid={error ? 'why-error' : 'why-fact'}>
      <div className={`grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-4 gap-y-3 py-4 lg:gap-x-0 ${error ? 'lg:min-h-[55px] lg:py-1' : 'lg:min-h-[91px] lg:py-3'} ${COLS}`}>
        <div className={`flex min-w-0 flex-col gap-1.5 lg:pr-8 ${inside ? 'pl-6' : ''}`}>
          <h3 id={id} className={error ? 'text-[14px] leading-5' : 'text-[18px] leading-[26px] tracking-[-0.01em]'} data-testid="why-words">
            {fail?.error ? <bdi className="font-mono [overflow-wrap:anywhere]">{fail.error}</bdi> : <Words bits={bits} />}
          </h3>
          {error ? (
            fail?.error && bits.length ? (
              <div className="text-[13px] leading-[18px] text-muted" data-testid="why-step">
                <Words bits={bits} />
              </div>
            ) : null
          ) : (
            <p className="text-[13px] leading-[18px] text-muted">{factKind({ ...fact, inside: inside ? fact.inside : undefined })}</p>
          )}
        </div>
        <div className="order-last col-span-2 flex min-w-0 flex-col gap-2 lg:order-none lg:col-span-1">
          <Bar who="failed runs" count={fact.a} label={label} failed />
          {error ? null : <Bar who="good runs" count={fact.b} label={label} />}
        </div>
        {n ? (
          <button
            type="button"
            onClick={toggle}
            aria-expanded={open}
            aria-controls={`${id}x`}
            aria-label={`Show ${n} example run${n === 1 ? '' : 's'}: ${[fail?.error, bitsText(bits)].filter(Boolean).join(', ')}`}
            className="justify-self-end py-1 text-[14px] leading-5 font-semibold whitespace-nowrap underline underline-offset-[3px] hover:decoration-2"
            data-testid="why-show"
          >
            {open ? 'Hide' : `Show ${n}`}
          </button>
        ) : (
          <span />
        )}
      </div>
      <div id={`${id}x`} hidden={!open}>
        {open ? <Examples fact={fact} question={question} /> : null}
      </div>
    </li>
  );
}

/**
 * One bar: its length is its share of the runs, on the scale of the page. The whole scale is 580 px of the column's
 * 696 at 1440 px wide, or less when the longest text after a bar needs the room (it may pass into the last column,
 * whose link is short). The numbers are the text; the bar is a picture of them.
 */
function Bar({ who, count, label, failed = false }: { who: string; count: WhyCount; label: number; failed?: boolean }) {
  return (
    <p className="flex [--over:0px] lg:[--over:56px]" data-testid={failed ? 'bar-failed' : 'bar-good'}>
      <span className="sr-only">{who}: </span>
      <span className="flex shrink-0 items-center gap-3 whitespace-nowrap" style={{ width: `min(83.333%, calc(100% + var(--over) - ${label}px))` }}>
        <span className={`h-3.5 min-w-[3px] shrink-0 rounded-[2px] ${!count.with ? 'bg-line' : failed ? 'bg-fail' : 'bg-good'}`} style={{ width: `${count.of ? (count.with / count.of) * 100 : 0}%` }} aria-hidden="true" />
        <span className={`text-[14px] leading-[18px] ${failed ? 'font-bold text-ink' : 'font-semibold text-muted'}`}>{share(count)}</span>
        <span className="text-[13px] leading-[18px] text-muted">{countText(count)}</span>
      </span>
    </p>
  );
}

// ---- the example runs ----

function Examples({ fact, question }: { fact: WhyFact; question: WhySearch }) {
  return (
    <ul className="flex flex-col pb-4" data-testid="why-examples">
      {fact.examples.map((e) => (
        <Example key={e.traceId} e={e} mark={markOf(fact)} question={question} />
      ))}
    </ul>
  );
}

/** One example run: a link to the step that has the fact (its words marked), and the same step in a good run. */
function Example({ e, mark, question }: { e: WhyExample; mark?: string; question: WhySearch }) {
  const [compare, setCompare] = useState(false);
  const run = useQuery({
    queryKey: ['trace', e.traceId],
    queryFn: ({ signal }) => api<TraceList>('/v1/traces/find', { filter: { traceId: e.traceId }, limit: 1, previewChars: 0 }, signal),
  });
  const t = run.data?.traces[0];
  if (run.data && !t) return <li className="border-t border-line py-3 text-[13px] leading-[18px] text-muted">This run is no longer in the store.</li>;
  return (
    <li className="flex flex-col gap-2 border-t border-line py-3 text-[13px] leading-[18px]" data-testid="why-example">
      <div className="flex flex-wrap items-center gap-x-5 gap-y-2">
        <Link to="/trace/$traceId" params={{ traceId: e.traceId }} search={{ span: e.spanId, q: mark }} className="flex min-w-0 items-center gap-2.5 font-medium underline decoration-line-strong underline-offset-[3px] hover:decoration-ink" data-testid="why-open">
          <span className="h-2 w-2 shrink-0 rounded-full bg-fail" aria-hidden="true" />
          <bdi className="truncate">{t?.name || `Run ${clip(e.traceId, 32)}`}</bdi>
        </Link>
        {t ? (
          <span className="font-mono text-muted" title={dateTime(t.startedAt)}>
            {started(t.startedAt)} · {took(t.startedAt, t.endedAt)}
          </span>
        ) : null}
        {t && !compare ? (
          <button type="button" onClick={() => setCompare(true)} className="text-muted underline decoration-line-strong underline-offset-[3px] hover:text-ink" data-testid="why-compare">
            Compare with a good run
          </button>
        ) : null}
      </div>
      {t && compare ? <Compared t={t} question={question} /> : null}
    </li>
  );
}

/** A good run of the question with the name of this one: the last one before it, else the newest. */
async function goodRun(t: TraceRef, question: WhySearch, signal: AbortSignal): Promise<TraceRef | undefined> {
  const good = whyQuery(question, Date.now()).b;
  for (const to of [t.startedAt, good.filter?.to]) {
    const found = await api<TraceList>('/v1/traces/find', { ...good, filter: { ...good.filter, name: t.name ?? undefined, to }, limit: 1, previewChars: 0 }, signal);
    if (found.traces[0]) return found.traces[0];
  }
  return undefined;
}

const DIFFERS: Record<string, string> = { kind: 'kind', name: 'name', tool: 'tool', model: 'model', input: 'input', output: 'output', error: 'error', duration: 'time', tokens: 'tokens', cost: 'cost' };

/** The first step where this run and a good one differ (`POST /v1/traces/diff`), with a link to that step in both. */
function Compared({ t, question }: { t: TraceRef; question: WhySearch }) {
  const diff = useQuery({
    queryKey: ['why-diff', t.traceId, question],
    queryFn: async ({ signal }) => {
      const good = await goodRun(t, question, signal);
      return { good, diff: good ? await api<TraceDiff>('/v1/traces/diff', { a: good.traceId, b: t.traceId, previewChars: 0 }, signal) : null };
    },
    retry: false,
    staleTime: KEEP_MS,
  });
  const line = (text: ReactNode) => (
    <p className="text-muted" role="status" data-testid="why-compared">
      {text}
    </p>
  );
  if (diff.isError) return line(whyProblem(diff.error).text);
  if (!diff.data) return line('Comparing…');
  const { good, diff: d } = diff.data;
  if (!good || !d) return line('No good run with this name.');
  const first = d.firstDifference;
  const [a, b] = [first?.a != null ? d.a.steps[first.a] : undefined, first?.b != null ? d.b.steps[first.b] : undefined];
  const step = (s?: DiffStep) => <bdi className="font-semibold text-ink">{clip(s?.name || '(no name)', 80)}</bdi>;
  const what = !first
    ? d.a.truncated || d.b.truncated
      ? 'No difference found, but a run was too long: only its first steps were compared.'
      : 'Both runs did the same steps.'
    : first.change === 'onlyA'
      ? <>First difference: only the good run has {step(a)}.</>
      : first.change === 'onlyB'
        ? <>First difference: only the failed run has {step(b)}.</>
        : <>First difference: {step(b)}, other {(first.differs ?? []).map((f) => DIFFERS[f] ?? clip(f, 20)).join(', ')}.</>;
  const link = 'text-ink underline decoration-line-strong underline-offset-[3px] hover:decoration-ink';
  return (
    <div className="flex flex-wrap gap-x-5 gap-y-1 [overflow-wrap:anywhere]">
      {line(what)}
      <Link to="/trace/$traceId" params={{ traceId: t.traceId }} search={{ span: b?.spanId }} className={link}>
        Failed run
      </Link>
      <Link to="/trace/$traceId" params={{ traceId: good.traceId }} search={{ span: a?.spanId }} className={link} data-testid="why-good-run">
        Good run
      </Link>
    </div>
  );
}
