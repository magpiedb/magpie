// Where the words of a search are in a text, for the yellow marks. The ENGINE decides which traces and spans match
// (its tokenizer, D-ui-5); this only finds the places to mark in the text the page shows, in the browser: a word
// as a whole word, a phrase as its words with anything that is not a letter or a digit between them, a prefix at
// the start of a word, a piece anywhere. Letters are compared without case. Plain text in, ranges out: never HTML.

import type { Text } from './types';
import { parse } from './search';

export type Range = [start: number, end: number];

const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
const LETTER = '[\\p{L}\\p{N}]';
const before = `(?<!${LETTER})`;
const after = `(?!${LETTER})`;

/** The words of a text as the store's tokenizer cuts them (near enough): runs of letters and digits. */
const tokens = (s: string) => s.match(/[\p{L}\p{N}]+/gu) ?? [];

function pattern(t: Text): string | null {
  if ('words' in t) {
    const w = tokens(t.words);
    return w.length ? w.map((x) => before + esc(x) + after).join('|') : null;
  }
  if ('phrase' in t) {
    const w = tokens(t.phrase);
    return w.length ? before + w.map(esc).join(`${'[^\\p{L}\\p{N}]+'}`) + after : null;
  }
  if ('prefix' in t) {
    const w = tokens(t.prefix);
    return w.length ? before + w.map(esc).join('[^\\p{L}\\p{N}]+') : null;
  }
  const w = tokens(t.contains);
  return w.length ? w.map(esc).join('[^\\p{L}\\p{N}]+') : null;
}

/** One regular expression for every text part of a search, or null when it has none. */
export function matcher(texts: Text[]): RegExp | null {
  const ps = texts.map(pattern).filter((p): p is string => !!p);
  return ps.length ? new RegExp(ps.map((p) => `(?:${p})`).join('|'), 'giu') : null;
}

/** The text parts of a search box text (fields such as `model:x` are not marked). */
export function matcherOf(q: string | undefined): RegExp | null {
  return q ? matcher(parse(q).texts) : null;
}

/** Every place of the search in `text`, in order, at most `max`. */
export function ranges(text: string, re: RegExp | null, max = 2000): Range[] {
  if (!re || !text) return [];
  const out: Range[] = [];
  re.lastIndex = 0;
  for (let m = re.exec(text); m && out.length < max; m = re.exec(text)) {
    if (m[0].length === 0) {
      re.lastIndex++;
      continue;
    }
    out.push([m.index, m.index + m[0].length]);
  }
  return out;
}

export function count(text: string, re: RegExp | null): number {
  return ranges(text, re).length;
}

/** The text cut into plain parts and marked parts. */
export function segments(text: string, rs: Range[]): { text: string; hit: boolean }[] {
  const out: { text: string; hit: boolean }[] = [];
  let at = 0;
  for (const [s, e] of rs) {
    if (s > at) out.push({ text: text.slice(at, s), hit: false });
    out.push({ text: text.slice(s, e), hit: true });
    at = e;
  }
  if (at < text.length) out.push({ text: text.slice(at), hit: false });
  return out;
}

/**
 * The line of a preview to show in a row of the trace list: the first line with a hit (else the first line with
 * text), its role (`user` of `user: Hi`) apart, and cut so that the hit is near the start.
 */
export function firstMatch(preview: string, re: RegExp | null, lead = 60): { role: string | null; text: string; hits: Range[] } {
  const lines = preview.split('\n');
  let line = lines.find((l) => ranges(l, re, 1).length > 0) ?? lines.find((l) => l.trim()) ?? '';
  let role: string | null = null;
  const r = /^(system|user|assistant|tool|developer|model|human|ai|function):\s?/i.exec(line);
  if (r) {
    role = r[1].toLowerCase();
    line = line.slice(r[0].length);
  }
  line = line.replace(/\s+/g, ' ');
  let hits = ranges(line, re);
  if (hits.length && hits[0][0] > lead) {
    let cut = hits[0][0] - lead;
    const space = line.indexOf(' ', cut);
    if (space >= 0 && space < hits[0][0]) cut = space + 1;
    line = '…' + line.slice(cut);
    hits = ranges(line, re);
  }
  return { role, text: line, hits };
}
