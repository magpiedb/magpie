import { describe, expect, it } from 'vitest';
import { count, firstMatch, matcher, matcherOf, ranges, segments } from './highlight';

const marked = (text: string, q: string) => ranges(text, matcherOf(q)).map(([s, e]) => text.slice(s, e));

describe('the places of a search in a text', () => {
  it('marks whole words, without case', () => {
    expect(marked('Refund policy: the refund is refunded. REFUND!', '"refund"')).toEqual(['Refund', 'refund', 'REFUND']);
    expect(marked('Refund policy: the refund is refunded. REFUND!', 'refund ab')).toEqual(['Refund', 'refund', 'REFUND']);
  });
  it('marks the last word also at the start of a longer word (D-ui-10)', () => {
    expect(marked('Refund policy: the refund is refunded. REFUND!', 'refund')).toEqual(['Refund', 'refund', 'refund', 'REFUND']);
  });
  it('marks every word of a words search, each where it is', () => {
    expect(marked('the policy of refund', 'refund policy')).toEqual(['policy', 'refund']);
  });
  it('marks a phrase as its words next to each other, whatever is between them', () => {
    expect(marked('our refund policy, a refund-policy and a policy refund', '"refund policy"')).toEqual(['refund policy', 'refund-policy']);
  });
  it('marks a prefix at the start of a word, and a piece anywhere', () => {
    expect(marked('refunded prefund', 'refu*')).toEqual(['refu']);
    expect(marked('refunded prefund', '*fund*')).toEqual(['fund', 'fund']);
  });
  it('does not mark field parts of the box', () => {
    expect(matcherOf('model:gpt-4o is:error')).toBeNull();
    expect(marked('gpt-4o said refund', 'model:gpt-4o refund')).toEqual(['refund']);
  });
  it('takes signs of regular expressions as text', () => {
    // Signs are not in the store's index: the phrase "a.b" is the words a and b next to each other, as is a*b.
    expect(marked('a.b (c) [d] a*b ab', '"a.b"')).toEqual(['a.b', 'a*b']);
    expect(marked('x (c) y', '"(c)"')).toEqual(['c']);
    expect(() => matcher([{ words: '(((' }])).not.toThrow();
    expect(matcher([{ words: '(((' }])).toBeNull();
  });
  it('knows letters of other scripts', () => {
    expect(marked('Привет мир, приветствие', '"привет"')).toEqual(['Привет']);
    expect(marked('Привет мир, приветствие', 'привет')).toEqual(['Привет', 'привет']);
    expect(marked('数据库 内存不足', '内存不足')).toEqual(['内存不足']);
  });
  it('counts and cuts', () => {
    const text = 'a refund, a refund';
    const re = matcherOf('refund');
    expect(count(text, re)).toBe(2);
    expect(segments(text, ranges(text, re))).toEqual([
      { text: 'a ', hit: false },
      { text: 'refund', hit: true },
      { text: ', a ', hit: false },
      { text: 'refund', hit: true },
    ]);
    expect(ranges(text, null)).toEqual([]);
  });
  it('finds the first line with a hit in a preview, with its role apart', () => {
    const m = firstMatch('system: You are a helper.\nuser: Hi, what is your refund policy?', matcherOf('"refund policy"'));
    expect(m.role).toBe('user');
    expect(m.text).toBe('Hi, what is your refund policy?');
    expect(m.hits).toHaveLength(1);
    const none = firstMatch('plain text with no role', matcherOf('refund'));
    expect(none).toEqual({ role: null, text: 'plain text with no role', hits: [] });
  });
  it('cuts a long line so that the hit is near the start', () => {
    const long = 'word '.repeat(60) + 'refund here';
    const m = firstMatch(long, matcherOf('refund'));
    expect(m.text.startsWith('…')).toBe(true);
    expect(m.hits[0][0]).toBeLessThanOrEqual(61);
    expect(m.text.slice(m.hits[0][0], m.hits[0][1])).toBe('refund');
  });
});
