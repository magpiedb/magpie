import { describe, expect, it } from 'vitest';
import { axisLabel, bucketWords, bytes, compact, dollars, duration, int, nanos, percent } from './format';

describe('formats', () => {
  it('writes numbers as the design does', () => {
    expect([int(12410), compact(18402), compact(1_240_000), compact(5_310_000), compact(812_345)]).toEqual(['12,410', '18,402', '1.24 M', '5.31 M', '812 K']);
    expect([dollars(61.4), dollars(0.041), dollars(0.0183), dollars(0), dollars(1234.5), nanos(41_000_000)]).toEqual(['$61.40', '$0.041', '$0.0183', '$0', '$1,234.50', '$0.041']);
    expect([duration(9840), duration(30_200), duration(660), duration(4100, true), duration(12_800, true), duration(4), duration(125_000), duration(3_840_000)]).toEqual([
      '9.84 s',
      '30.2 s',
      '0.66 s',
      '4.1 s',
      '12.8 s',
      '4 ms',
      '2m 5s',
      '1h 4m',
    ]);
    expect([percent(38, 412), percent(1, 3), percent(0, 0)]).toEqual(['9.2%', '33%', '—']);
    expect([bytes(2_520_000), bytes(999)]).toEqual(['2.52 MB', '999 B']);
    expect([bucketWords(1_800_000), bucketWords(3_600_000), bucketWords(86_400_000 * 2)]).toEqual(['30 minutes', 'hour', '2 days']);
  });
  it('names the time of an axis by the day', () => {
    const now = new Date(2026, 11, 4, 14, 0).getTime();
    expect(axisLabel(new Date(2026, 11, 4, 4, 0).getTime(), 1_800_000, now)).toBe('04:00');
    expect(axisLabel(new Date(2026, 11, 3, 20, 0).getTime(), 1_800_000, now)).toBe('yesterday 20:00');
    expect(axisLabel(new Date(2026, 11, 1, 20, 0).getTime(), 1_800_000, now)).toBe('Dec 1 20:00');
    expect(axisLabel(new Date(2026, 11, 4, 13, 38, 17).getTime(), 1000, now)).toBe('13:38:17');
  });
});
