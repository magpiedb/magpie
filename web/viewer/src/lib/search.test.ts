import { describe, expect, it } from 'vitest';
import { narrows, parse, textFilter, traceQuery } from './search';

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
    expect(parse('http://x.y foo:bar').texts).toEqual([{ words: 'http://x.y foo:bar' }]);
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
});
