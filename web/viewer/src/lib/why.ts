// The page "Why did it break?" (ANU-135): the question from a search of the trace list, and the answer of
// `POST /v1/traces/why` in short words. The engine finds the facts and counts them; nothing is worked out here but
// the words and the percents. A text of the answer stays a text: every function gives parts, never HTML.

import { ApiError } from './api';
import { dateTime, duration, int } from './format';
import { FEW, FIELD_LABELS, FIELDS, RANGE_LABELS, traceQuery, type WhySearch } from './search';
import type { WhyAnswer, WhyFact, WhyPart, WhyQuery, WhyRuns } from './types';

/** Facts asked for (the most the route gives) and facts shown at first: the rest opens with no second question. */
export const ASKED = 20;
export const SHOWN = 5;

/**
 * The failed runs of a search against the good runs of the same search. Both groups are always given: with no `b`
 * the route takes every other run of the time range, and a search for one service would then only find that service.
 */
export function whyQuery(s: WhySearch, now: number): WhyQuery {
  const group = (hasError: boolean) => {
    const q = traceQuery(s, now);
    return { ...q, filter: { ...q.filter, hasError } };
  };
  return { a: group(true), b: group(false), compare: 'beforeFailure', limit: ASKED };
}

// ---- the question in words ----

/** "last 24 hours", "2026-12-01 10:00:00 to now"; nothing for any time. */
export function rangeText(s: WhySearch): string {
  const r = s.range ?? 'all';
  if (r === 'all') return '';
  if (r !== 'custom') return RANGE_LABELS[r].toLowerCase();
  const at = (v?: string) => (v && Number.isFinite(new Date(v).getTime()) ? dateTime(new Date(v).getTime()).replace(/:00$/, '') : '');
  const [from, to] = [at(s.from), at(s.to)];
  if (from && to) return `${from} to ${to}`;
  return from ? `since ${from}` : to ? `until ${to}` : '';
}

/** The conditions of the question that are not the time: the search text and each field. */
export function filterTexts(s: WhySearch): { label: string; value: string }[] {
  const out = s.q?.trim() ? [{ label: s.in ? `${s.in} only` : '', value: s.q.trim() }] : [];
  for (const f of FIELDS) {
    const v = s[f]?.trim();
    if (v) out.push({ label: FIELD_LABELS[f], value: v });
  }
  return out;
}

const runs = (n: number, word: string) => `${int(n)} ${word} run${n === 1 ? '' : 's'}`;

// ---- a fact in words ----

/** A piece of a fact. `name`: strong. `plain`: the words between. `found`: the words that the search found (yellow). */
export interface Bit {
  as: 'name' | 'plain' | 'found';
  text: string;
}

const name = (text: string): Bit => ({ as: 'name', text });
const plain = (text: string): Bit => ({ as: 'plain', text });

/** A text cut to `max` characters, never inside one (an emoji is one). */
export function clip(text: string, max: number): string {
  if (text.length <= max) return text;
  const chars = Array.from(text);
  return chars.length <= max ? text : `${chars.slice(0, max).join('')}…`;
}

const NAME = 80;
const FOUND = 160;

const oneLine = (text: string) => text.replace(/\s+/g, ' ').trim();
/** The words of a text with nothing between them, for a compare. */
const bare = (text: string) => ` ${text.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim()} `;

/**
 * The words of a word or phrase: the text as it is stored when the engine gives one, else as the search takes it. Of
 * a stored text with more lines, the line that has the words: `paid_with: gift card` and the next line, `status`,
 * must not become "gift card status". The count is of the words, so it is the count of that line too.
 */
function wordsOf(p: WhyPart): string {
  const longer = p.longer ?? p.text;
  return oneLine(longer.split('\n').find((l) => bare(l).includes(bare(p.text))) ?? longer);
}

const VALUES: Record<string, string> = { model: 'Model is', userId: 'User is', service: 'Service is', environment: 'Environment is', tag: 'Tag is', kind: 'A step of kind' };
const attribute = (field: string) => (field.startsWith('attributes.') ? field.slice('attributes.'.length) : field);

/** One thing in words. The place of the words is what the route says: an `input` is of the user only with `by`. */
export function partBits(p: WhyPart): Bit[] {
  switch (p.kind) {
    case 'word':
    case 'phrase': {
      const found: Bit = { as: 'found', text: clip(wordsOf(p), FOUND) };
      // A name is a part of its own: a right-to-left one must not turn the words after it around.
      if (p.tool !== undefined) return [name(clip(p.tool, NAME)), name('said'), found];
      if (p.field === 'input') return [name(p.by === 'user' ? 'The user wrote' : 'An input has'), found];
      if (p.field === 'output') return [name('An output has'), found];
      if (p.field === 'error') return [name('An error says'), found];
      return [name(clip(attribute(p.field), NAME)), name('has'), found];
    }
    case 'value':
      if (p.field === 'tool') return [name(clip(p.text, NAME)), plain('was called')];
      if (p.field === 'name') return [name(clip(p.text, NAME)), plain('ran')];
      return [...(VALUES[p.field] ? [plain(VALUES[p.field])] : [plain(clip(attribute(p.field), NAME)), plain('is')]), name(clip(p.text, NAME))];
    case 'order':
      return [name(clip(p.text, NAME)), plain('ran before'), name(clip(p.then ?? '', NAME))];
    case 'repeat':
      return [name(clip(p.text, NAME)), plain('ran'), name(`${int(p.times)} times`), plain('or more')];
    case 'failedStep':
      return [name(clip(p.text, NAME)), plain('failed first')];
    case 'more':
      if (p.field === 'tokens') return [plain('More than'), name(`${int(Number(p.text))} tokens`)];
      if (p.field === 'durationMs') return [plain('Took more than'), name(duration(Number(p.text), true))];
  }
  return [];
}

const KINDS = ['word', 'phrase', 'value', 'order', 'repeat', 'failedStep', 'more'];

/** A fact in words: its one or two parts, joined by "and". A kind that this page does not know: the engine's words. */
export function factBits(f: WhyFact): Bit[] {
  if (!f.parts.length || f.parts.some((p) => !KINDS.includes(p.kind))) return [plain(clip(f.fact, FOUND))];
  const all = f.parts.map(partBits);
  if (all.some((b) => !b.length)) return [plain(clip(f.fact, FOUND))];
  return all.flatMap((bits, i) => (i ? [plain('and'), ...bits] : bits));
}

/** The same as one text (a label for a screen reader). */
export const bitsText = (bits: Bit[]) => bits.map((b) => b.text).join(' ');

/**
 * A way to fail: the text of the error, as itself ("order not found"), and under it the step that failed first. The
 * route gives one of the two as the fact and the other, when exactly the same runs have it, in `sameRuns`.
 */
export function errorBits(f: WhyFact): { error?: string; step: Bit[] } {
  const all = f.parts.length === 1 ? [f.parts[0], ...(f.sameRuns ?? [])] : [];
  const error = all.find((p) => (p.kind === 'word' || p.kind === 'phrase') && p.field === 'error');
  const step = all.find((p) => p.kind === 'failedStep');
  if (error && (f.parts[0] === error || f.parts[0] === step)) return { error: clip(wordsOf(error), FOUND), step: step ? partBits(step) : [] };
  return { step: factBits(f) };
}

const PLACES: Record<string, string> = { input: 'an input', output: 'an output', error: 'an error' };

function partKind(p: WhyPart): string {
  switch (p.kind) {
    case 'word':
    case 'phrase': {
      const place = p.tool !== undefined ? 'a tool answer' : p.by === 'user' ? 'what the user wrote' : (PLACES[p.field] ?? 'an attribute');
      const n = p.words ?? (p.kind === 'word' ? 1 : 0);
      return n === 1 ? `a word in ${place}` : n > FOUND_WORDS ? `a text of ${int(n)} words in ${place}` : `words in ${place}`;
    }
    case 'value':
      return p.field === 'tool' ? 'a tool call' : p.field === 'name' ? 'a step' : p.field.startsWith('attributes.') ? 'value of an attribute' : 'value of a field';
    case 'order':
      return 'order of two steps';
    case 'repeat':
      return 'the same step again';
    case 'failedStep':
      return 'the first step that failed';
    case 'more':
      return p.field === 'tokens' ? 'tokens of the run' : 'time of the run';
  }
  return '';
}

/** From this many words on the count says more than "words". */
const FOUND_WORDS = 12;

/** The small line under a fact. */
export function factKind(f: WhyFact): string {
  const kind = f.parts.length > 1 ? 'two things in the same run' : f.parts.length ? partKind(f.parts[0]) : '';
  return f.inside === undefined ? kind : [kind, 'in some of the runs above'].filter(Boolean).join(', ');
}

/** The search that marks the words of a fact in an example run (`?q=`), when they are in a text that the page shows. */
export function markOf(f: WhyFact): string | undefined {
  const words = f.parts.find((p) => (p.kind === 'word' || p.kind === 'phrase') && !p.field.startsWith('attributes.'))?.text.replace(/"/g, ' ').trim();
  return words ? `"${words}"` : undefined;
}

/**
 * The facts in the order of the page: the surest first, as the engine gives them, and each fact that is only inside
 * another one right under that one. `at`: its index in the answer.
 */
export function ordered(facts: WhyFact[]): { fact: WhyFact; at: number; inside: boolean }[] {
  const within = (i: number) => {
    const p = facts[i].inside;
    return p !== undefined && p !== i && facts[p] !== undefined && facts[p].inside === undefined ? p : undefined;
  };
  return facts.flatMap((fact, at) => {
    if (within(at) !== undefined) return [];
    return [{ fact, at, inside: false }, ...facts.flatMap((f, i) => (within(i) === at ? [{ fact: f, at: i, inside: true }] : []))];
  });
}

// ---- the counts ----

/** The share of a count in percent: `65%`, `1.0%`, `<0.1%`; never `100%` or `0%` when it is not all or none. */
export function share({ with: n, of }: { with: number; of: number }): string {
  if (!of) return '0%';
  const p = (n / of) * 100;
  if (p === 0 || p === 100) return `${p}%`;
  if (p < 0.1) return '<0.1%';
  if (p > 99) return '>99%';
  return p < 9.95 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
}

export const countText = (c: { with: number; of: number }) => `${int(c.with)} of ${int(c.of)}`;

/** About the pixels of the texts after a bar (14 and 13 px Inter): the bars get the room that the longest one leaves. */
export function labelWidth(c: { with: number; of: number }): number {
  const px = (s: string, digit: number) => [...s].reduce((w, ch) => w + (/\d/.test(ch) ? digit : ch === '%' ? 13 : ch === ' ' || ch === ',' || ch === '.' ? 4.4 : 8.6), 0);
  return Math.ceil(24 + px(share(c), 9.3) + px(countText(c), 8.4));
}

// ---- the answer in one line ----

/** Under the title: "638 failed runs against 17,764 good ones, last 24 hours". */
export const answerTitle = (a: WhyAnswer, s: WhySearch): [failed: string, rest: string] => {
  const range = rangeText(s);
  return [runs(a.a.runs, 'failed'), ` against ${int(a.b.runs)} good one${a.b.runs === 1 ? '' : 's'}${range ? `, ${range}` : ''}`];
};

/** Why there is nothing to compare, or nothing was found, in one line; null when there are facts. */
export function emptyText(a: WhyAnswer): string | null {
  if (!a.a.runs) return 'No failed runs here.';
  if (!a.b.runs) return 'No good runs here to compare with.';
  if (a.facts.length) return null;
  if (!a.a.read || !a.b.read) return 'No run could be read.';
  for (const [g, word] of [[a.a, 'failed'], [a.b, 'good']] as [WhyRuns, string][]) {
    if (g.read < FEW) return `Only ${runs(g.read, word)}. It takes about ${FEW} to tell.`;
  }
  return 'Nothing before the failure separates these runs from the good ones.';
}

/** "Read 2,000 of 17,764 good runs." when not every run was read; null when all were. */
export function sampleText(a: WhyAnswer): string | null {
  const part = (g: WhyRuns, word: string) => (g.read < g.runs ? [`${int(g.read)} of ${int(g.runs)} ${word}`] : []);
  const parts = [...part(a.a, 'failed'), ...part(a.b, 'good')];
  return parts.length ? `Read ${parts.join(' and ')} runs.` : null;
}

/** What was not looked at, without the sentence about the sample (the page has its own, `sampleText`). */
export const notLookedAt = (a: WhyAnswer) => a.notLookedAt.filter((s) => !s.startsWith('A sample was read, not every run.'));

// ---- an answer that did not come ----

/** An error in plain words, and whether to ask again can help. */
export function whyProblem(error: unknown): { text: string; again: boolean } {
  if (!(error instanceof ApiError)) return { text: 'No answer from the server.', again: true };
  const { status, message } = error;
  if (status === 429 || (status === 400 && message.includes('another question'))) return { text: 'Another question is running. Try again in a few seconds.', again: true };
  if (status === 400 && message.includes('time or memory limit')) return { text: 'This took too long. Try a shorter time range.', again: true };
  // A server before this route: 405, because it reads `why` as a trace id, and that path has only GET.
  if (status === 404 || status === 405) return { text: 'This server cannot answer this yet. It needs a newer magpie-server.', again: false };
  if (status === 401) return { text: 'This server asks for an API key.', again: true };
  if (status === 403) return { text: 'This API key may not read.', again: false };
  if (status === 408 || status === 504) return { text: 'The server took too long.', again: true };
  if (status >= 500) return { text: 'The server could not answer.', again: true };
  return { text: `The server refused the question: ${message}`, again: false };
}
