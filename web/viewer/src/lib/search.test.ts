import { describe, expect, it } from 'vitest';
import { narrows, parse, settled, textFilter, traceQuery } from './search';

const NOW = 1_800_000_000_000;

describe('the syntax of the search box', () => {
  it('reads words, phrases, prefixes, pieces, fields and is:error', () => {
    expect(parse('"refund policy" AND model:gpt-5 annual plan refu* *fund* user:"Ana B" is:error')).toEqual({
      texts: [{ words: 'annual plan' }, { phrase: 'refund policy' }, { prefix: 'refu' }, { contains: 'fund' }],
      fields: { model: 'gpt-5', user: 'Ana B' },
      errors: true,
    });
  });
  it('takes an unknown key as words', () => {
    expect(parse('http://x.y foo:bar ab').texts).toEqual([{ words: 'http://x.y foo:bar ab' }]);
  });
  it('makes the body of /v1/traces/find: text parts in one span, fields as conditions', () => {
    expect(traceQuery({ q: '"refund policy" model:gpt-5', range: '24h', service: 'checkout', errors: true }, NOW)).toEqual({
      filter: { from: NOW - 86_400_000, hasError: true, service: 'checkout' },
      anySpan: [{ text: { phrase: 'refund policy' } }, { model: 'gpt-5' }],
    });
    expect(traceQuery({ q: 'a "b c"' }, NOW)).toEqual({ filter: {}, anySpan: [{ and: [{ text: { words: 'a' } }, { text: { phrase: 'b c' } }] }] });
    expect(traceQuery({}, NOW)).toEqual({ filter: {} });
  });
  it('lets a chip win over the same key in the box', () => {
    expect(traceQuery({ q: 'user:a', user: 'b' }, NOW).filter?.userId).toBe('b');
  });
  it('reads a custom range', () => {
    const q = traceQuery({ range: 'custom', from: '2027-01-15T10:00', to: 'nonsense' }, NOW);
    expect(q.filter?.from).toBe(new Date('2027-01-15T10:00').getTime());
    expect(q.filter?.to).toBeUndefined();
  });
  it('knows when a search narrows the list', () => {
    expect(narrows({})).toBe(false);
    expect(narrows({ range: 'all' })).toBe(false);
    expect(narrows({ q: 'x' })).toBe(true);
    expect(narrows({ range: '1h' })).toBe(true);
    expect(narrows({ model: 'm' })).toBe(true);
  });
  it('gives the span condition of the text parts alone', () => {
    expect(textFilter('model:x')).toBeNull();
    expect(textFilter('refund model:x')).toEqual({ text: { words: 'refund' } });
  });
  it('puts every text part, and no field, on the side of the search (ANU-162)', () => {
    const q = 'annual "refund policy" refu* *fund* model:gpt-5';
    for (const [side, key] of [['input', 'inputText'], ['output', 'outputText'], [undefined, 'text']] as const) {
      const words = { and: [{ [key]: { words: 'annual' } }, { [key]: { phrase: 'refund policy' } }, { [key]: { prefix: 'refu' } }, { [key]: { contains: 'fund' } }] };
      expect(textFilter(q, side)).toEqual(words);
      expect(traceQuery({ q, in: side }, NOW).anySpan).toEqual([words, { model: 'gpt-5' }]);
    }
    expect(traceQuery({ in: 'input' }, NOW)).toEqual({ filter: {} });
    expect(narrows({ in: 'input' })).toBe(false);
    // A word that looks like the side stays a word.
    expect(textFilter('input:refund')).toEqual({ text: { prefix: 'input:refund' } });
  });

  it('reads the last plain word of 3 letters or more as the start of a word (D-ui-10)', () => {
    expect(parse('kett').texts).toEqual([{ prefix: 'kett' }]);
    expect(parse('refund polic').texts).toEqual([{ words: 'refund' }, { prefix: 'polic' }]);
    expect(parse('refund AND polic').texts).toEqual([{ words: 'refund' }, { prefix: 'polic' }]);
    expect(parse('kettle.').texts).toEqual([{ prefix: 'kettle.' }]);
    // The floor counts the last run of letters: `gpt-4` would be the 1-letter prefix `4*` after `gpt`.
    expect(parse('a gpt-4').texts).toEqual([{ words: 'a gpt-4' }]);
    expect(parse('gpt-4o').texts).toEqual([{ words: 'gpt-4o' }]);
    expect(parse('foo:bar').texts).toEqual([{ prefix: 'foo:bar' }]);
    // Too short, quoted, a field, a star of its own or no letters: as before.
    expect(parse('ke').texts).toEqual([{ words: 'ke' }]);
    expect(parse('"kett"').texts).toEqual([{ phrase: 'kett' }]);
    expect(parse('kettle model:x').texts).toEqual([{ words: 'kettle' }]);
    expect(parse('kettle *fund').texts).toEqual([{ words: 'kettle' }, { contains: 'fund' }]);
    expect(parse('kettle --').texts).toEqual([{ words: 'kettle --' }]);
    expect(traceQuery({ q: 'refund polic' }, NOW).anySpan).toEqual([{ and: [{ text: { words: 'refund' } }, { text: { prefix: 'polic' } }] }]);
    expect(textFilter('kett')).toEqual({ text: { prefix: 'kett' } });
  });
  it('knows when a text that is still being typed is worth a search (D-ui-10)', () => {
    for (const q of ['', '  ', 'ket', 'refund pol', 'model:x', 'is:error', '"refund policy"', 'refu*', 'kettle --']) expect(settled(q), q).toBe(true);
    for (const q of ['k', 'ke', 'refund p', 'refund po', '"refund pol', 'model:', 'refund user:']) expect(settled(q), q).toBe(false);
    expect(settled('gpt-4'), 'gpt-4: words, searched as typed').toBe(true);
  });
});
