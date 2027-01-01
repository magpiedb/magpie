// The search box and the filter chips -> the JSON of `POST /v1/traces/find` (crates/core/src/query.rs).
//
// The syntax of the box (D-ui-5):
//   refund policy        every word, in one span (input or output)
//   "refund policy"      the words next to each other (a phrase)
//   refu*                a word that starts so (prefix)
//   *fund*  or  *fund    a piece of a word, as SQL LIKE '%fund%' (contains)
//   model:gpt-5          a field: model, kind, service, env, user, session, name, tag, trace; a value with spaces in
//                        quotes (user:"Ana B")
//   is:error             traces with a failed span
//   AND                  allowed and skipped: every part must hold
// All text parts must be in the SAME span (as the viewer before); a field part is a condition of its own.
// The list beside the box (`in` in the URL, ANU-162) says where they must be: in both (the input or the output, the
// default), in the input only, in the output only. It is for all text parts, and never for a field part.
// The LAST part, when it is a plain word that ends in a run of at least PREFIX_LAST_MIN letters or digits, is the start of a word
// (D-ui-10, as the "prefix last" of Algolia and Meilisearch): `kett` finds `kettle` while you type. Quotes keep a
// whole word: `"kett"`.

import type { SpanFilter, Text, TraceFilter, TraceQuery } from './types';

/** The fields a chip or a `key:value` part can set. */
export const FIELDS = ['model', 'kind', 'service', 'env', 'user', 'session', 'name', 'tag', 'trace'] as const;
export type Field = (typeof FIELDS)[number];

export const FIELD_LABELS: Record<Field, string> = {
  model: 'model',
  kind: 'kind',
  service: 'service',
  env: 'environment',
  user: 'user',
  session: 'session',
  name: 'trace name',
  tag: 'tag',
  trace: 'trace id',
};

const ALIASES: Record<string, Field> = { environment: 'env', userid: 'user', sessionid: 'session', traceid: 'trace' };

export interface Parsed {
  texts: Text[];
  fields: Partial<Record<Field, string>>;
  errors: boolean;
}

/** The parts of a search text, in order: quoted parts stay one part (with the key before them). */
function parts(q: string): string[] {
  const out: string[] = [];
  const re = /(?:[^\s"]+:)?"[^"]*"?|\S+/g;
  for (const m of q.matchAll(re)) out.push(m[0]);
  return out;
}

const unquote = (s: string) => s.replace(/^"/, '').replace(/"$/, '');

/** The least letters and digits of the last run of a last word that is read as the start of a word (D-ui-10): the
 * engine expands that run, and a run of 1 or 2 (the `4` of `gpt-4`) matches a large part of the term dictionary. */
export const PREFIX_LAST_MIN = 3;

const letters = (s: string) => (s.match(/[\p{L}\p{N}]/gu) ?? []).length;
const lastRun = (s: string) => (s.match(/[\p{L}\p{N}]+/gu) ?? []).at(-1)?.length ?? 0;

export function parse(q: string): Parsed {
  const out: Parsed = { texts: [], fields: {}, errors: false };
  const words: string[] = [];
  const all = parts(q.trim()).filter((p) => p !== 'AND');
  const last = all.length - 1;
  for (const [i, p] of all.entries()) {
    if (p === 'AND') continue;
    const kv = /^([A-Za-z]+):(.+)$/.exec(p);
    if (kv) {
      const key = kv[1].toLowerCase();
      const value = unquote(kv[2]).trim();
      if (key === 'is' && /^(error|errors|failed)$/i.test(value)) {
        out.errors = true;
        continue;
      }
      const field = (FIELDS as readonly string[]).includes(key) ? (key as Field) : ALIASES[key];
      if (field && value) {
        out.fields[field] = value;
        continue;
      }
    }
    if (p.startsWith('"')) {
      const phrase = unquote(p).trim();
      if (phrase) out.texts.push({ phrase });
      continue;
    }
    if (p.startsWith('*') && p.replace(/\*/g, '')) {
      out.texts.push({ contains: p.replace(/\*/g, '') });
      continue;
    }
    if (p.endsWith('*') && p.replace(/\*/g, '')) {
      out.texts.push({ prefix: p.replace(/\*/g, '') });
      continue;
    }
    if (i === last && !p.includes('*') && lastRun(p) >= PREFIX_LAST_MIN) {
      out.texts.push({ prefix: p });
      continue;
    }
    words.push(p);
  }
  if (words.length) out.texts.unshift({ words: words.join(' ') });
  return out;
}

/** True when a text that is still being typed is worth a search: it is empty (the whole list), or it has no open
 * quote, its last part is not a key with no value yet (`model:`), and not a plain word of 1 or 2 letters (`k`,
 * `ke`). A longer word whose last run is short (`gpt-4`) is searched as a whole word (D-ui-10). */
export function settled(q: string): boolean {
  const t = q.trim();
  if (!t) return true;
  if ((t.match(/"/g) ?? []).length % 2 === 1) return false;
  const all = parts(t).filter((p) => p !== 'AND');
  const p = all[all.length - 1];
  if (!p) return true;
  if (/^[A-Za-z]+:$/.test(p)) return false;
  const plain = !p.includes('"') && !p.includes('*') && !/^[A-Za-z]+:./.test(p);
  return !plain || letters(p) >= PREFIX_LAST_MIN || letters(p) === 0;
}

/** The time ranges of the range chip. */
export const RANGES = { '15m': 15 * 60e3, '1h': 3600e3, '24h': 86400e3, '7d': 7 * 86400e3, '30d': 30 * 86400e3 } as const;
export type Range = keyof typeof RANGES | 'all' | 'custom';
export const RANGE_LABELS: Record<Range, string> = {
  all: 'Any time',
  '15m': 'Last 15 minutes',
  '1h': 'Last hour',
  '24h': 'Last 24 hours',
  '7d': 'Last 7 days',
  '30d': 'Last 30 days',
  custom: 'From … to …',
};

/** Where the words of a search must be; none: in the input or in the output. */
export type Side = 'input' | 'output';

/** The search state of the trace list (the URL holds it). */
export interface ListSearch {
  q?: string;
  in?: Side;
  range?: Range;
  from?: string; // datetime-local, for range=custom
  to?: string;
  errors?: boolean;
  model?: string;
  kind?: string;
  service?: string;
  env?: string;
  user?: string;
  session?: string;
  name?: string;
  tag?: string;
  trace?: string;
}

/** `{from, to}` in ms of the range of a search, at `now`. */
export function timeRange(s: Pick<ListSearch, 'range' | 'from' | 'to'>, now: number): { from?: number; to?: number } {
  if (s.range === 'custom') {
    const at = (v?: string) => (v ? new Date(v).getTime() : NaN);
    const from = at(s.from);
    const to = at(s.to);
    return { from: Number.isFinite(from) ? from : undefined, to: Number.isFinite(to) ? to : undefined };
  }
  const r = s.range && s.range !== 'all' ? RANGES[s.range] : undefined;
  return r ? { from: now - r } : {};
}

/** The conditions of a search (no limit, no cursor): the body of `/v1/traces/find` and of `/v1/traces/stats`. */
export function traceQuery(s: ListSearch, now: number): TraceQuery {
  const parsed = parse(s.q ?? '');
  const fields: Partial<Record<Field, string>> = { ...parsed.fields };
  for (const f of FIELDS) {
    const v = s[f]?.trim();
    if (v) fields[f] = v; // a chip wins over the same key in the box
  }
  const filter: TraceFilter = { ...timeRange(s, now) };
  if (s.errors || parsed.errors) filter.hasError = true;
  if (fields.user) filter.userId = fields.user;
  if (fields.session) filter.sessionId = fields.session;
  if (fields.name) filter.name = fields.name;
  if (fields.service) filter.service = fields.service;
  if (fields.env) filter.environment = fields.env;
  if (fields.tag) filter.tag = fields.tag;
  if (fields.trace) filter.traceId = fields.trace;
  const anySpan: SpanFilter[] = [];
  const words = textsFilter(parsed.texts, s.in);
  if (words) anySpan.push(words);
  if (fields.model) anySpan.push({ model: fields.model });
  if (fields.kind) anySpan.push({ kind: fields.kind });
  const q: TraceQuery = { filter };
  if (anySpan.length) q.anySpan = anySpan;
  return q;
}

/** True when the search narrows the list: words, a field, errors only, or a time range. */
export function narrows(s: ListSearch): boolean {
  const p = parse(s.q ?? '');
  return p.texts.length > 0 || p.errors || Object.keys(p.fields).length > 0 || !!s.errors || FIELDS.some((f) => !!s[f]?.trim()) || (!!s.range && s.range !== 'all');
}

/** Every text part, in one span, on the asked side; null when there is none. */
function textsFilter(texts: Text[], side?: Side): SpanFilter | null {
  const key = side === 'input' ? 'inputText' : side === 'output' ? 'outputText' : 'text';
  const all = texts.map((t): SpanFilter => ({ [key]: t }));
  return all.length > 1 ? { and: all } : (all[0] ?? null);
}

/** The span condition of the text parts alone (to find the spans of a trace that match), or null. */
export const textFilter = (q: string, side?: Side): SpanFilter | null => textsFilter(parse(q).texts, side);

// ---- "Why did it break?" (ANU-135): what the list and a trace need to link to it. The rest: lib/why.ts, which loads
// with that page.

/** The question, as the URL holds it: a search of the trace list. `failed only` is not in it: it is the question. */
export type WhySearch = Omit<ListSearch, 'errors'>;

/** The question of a search of the trace list: the same words, fields and time range. */
export function questionOf(s: ListSearch): WhySearch {
  const { errors: _, ...rest } = s;
  return rest;
}

/** With fewer runs in a group the engine can seldom tell anything from chance. */
export const FEW = 10;
