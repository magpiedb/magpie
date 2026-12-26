import { describe, expect, it } from 'vitest';
import { drawn, firstVisible, near } from './window';

/** A small random generator with a seed: the same cases on each run. */
const random = (seed: number) => () => ((seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff) / 0x7fffffff);

describe('the rows of a long tree that are drawn', () => {
  it('are the visible ones and as many again above and below', () => {
    expect(near(10_000, 36_000, 720, 36)).toEqual([980, 1040]);
    expect(near(10_000, 0, 720, 36)).toEqual([0, 40]);
    expect(near(10_000, 359_280, 720, 36)).toEqual([9960, 10_000]);
  });

  it('stay the same for a small scroll', () => {
    expect(near(10_000, 36_010, 700, 36)).toEqual(near(10_000, 36_040, 700, 36));
  });

  it('hold the selected row and the ones next to it, wherever they are', () => {
    expect(drawn(1000, [100, 160], 500)).toEqual([[100, 160], [499, 502]]);
    expect(drawn(1000, [100, 160], 5)).toEqual([[4, 7], [100, 160]]);
    expect(drawn(1000, [100, 160], 160)).toEqual([[100, 162]]);
    expect(drawn(1000, [100, 160], 0)).toEqual([[0, 2], [100, 160]]);
    expect(drawn(1000, [100, 160], 999)).toEqual([[100, 160], [998, 1000]]);
  });

  it('hold the first row when the selected one is not in the list: an arrow key goes there', () => {
    expect(drawn(1000, [100, 160], -1)).toEqual([[0, 1], [100, 160]]);
  });

  it('are parts of the list, in order, apart, with every visible row (5,000 random cases)', () => {
    const r = random(191);
    const int = (n: number) => Math.floor(r() * n);
    for (let k = 0; k < 5000; k++) {
      const count = 1 + int(r() < 0.5 ? 30 : 60_000);
      const rowHeight = 20 + r() * 40;
      const height = int(2500);
      const top = r() * (count * rowHeight + 200) - 100; // also a little above and below the rows
      const selected = int(count + 1) - 1;
      const parts = drawn(count, near(count, top, height, rowHeight), selected);
      let last = -1;
      for (const [a, b] of parts) {
        expect(a).toBeGreaterThan(last);
        expect(b).toBeGreaterThan(a);
        last = b;
      }
      expect(last).toBeLessThanOrEqual(count);
      const missing: number[] = [];
      const has = (i: number) => parts.some(([a, b]) => i >= a && i < b);
      for (const i of [selected - 1, selected, selected + 1]) if (i >= 0 && i < count && !has(i)) missing.push(i);
      if (top + height > 0 && top < count * rowHeight) {
        for (let i = firstVisible(count, top, rowHeight); i < count && i * rowHeight < top + height; i++) if (!has(i)) missing.push(i);
      }
      expect(missing).toEqual([]);
      expect(parts.reduce((n, [a, b]) => n + b - a, 0)).toBeLessThanOrEqual((3 * height) / rowHeight + 24);
    }
  });

  it('end with the list: a view of a longer list never points past the end', () => {
    expect(drawn(50, [980, 1040], 10)).toEqual([[9, 12]]);
    expect(drawn(0, [980, 1040], -1)).toEqual([]);
  });
});
