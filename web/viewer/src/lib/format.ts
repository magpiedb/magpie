// How numbers, money, times and sizes look in the viewer. Every function takes a value of the API and gives text.

export const dash = '—';

const isNum = (n: unknown): n is number => typeof n === 'number' && Number.isFinite(n);

/** 12,410 */
export function int(n: number | null | undefined): string {
  return isNum(n) ? Math.round(n).toLocaleString('en-US') : dash;
}

/** 18,402 below 100,000; 1.24 M, 5.31 M, 812 K above. */
export function compact(n: number | null | undefined): string {
  if (!isNum(n)) return dash;
  if (Math.abs(n) < 100_000) return int(n);
  for (const [div, unit] of [[1e12, 'T'], [1e9, 'B'], [1e6, 'M'], [1e3, 'K']] as const) {
    if (Math.abs(n) >= div) return `${trim((n / div).toPrecision(3))} ${unit}`;
  }
  return int(n);
}

const trim = (s: string) => (s.includes('.') ? s.replace(/0+$/, '').replace(/\.$/, '') : s);

/** US dollars: $61.40 at $1 and more, else three significant digits ($0.041, $0.0183). */
export function dollars(d: number | null | undefined): string {
  if (!isNum(d)) return dash;
  if (d === 0) return '$0';
  if (d < 0) return '-' + dollars(-d);
  if (d >= 1) return '$' + d.toLocaleString('en-US', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  if (d < 0.000001) return '<$0.000001';
  return '$' + trim(d.toPrecision(3));
}

/** Nano-dollars of the API (`costNanos`). */
export function nanos(n: number | null | undefined): string {
  return isNum(n) ? dollars(n / 1e9) : dash;
}

/**
 * A duration in ms: `4 ms` below 10 ms, `0.14 s` below a second, `9.84 s` / `30.2 s` below a minute (three
 * significant digits), then `2m 5s` and `1h 4m`. `short`: no trailing zeros (`4.1 s`, for a big number alone).
 */
export function duration(ms: number | null | undefined, short = false): string {
  if (!isNum(ms) || ms < 0) return dash;
  if (ms < 10) return `${Math.round(ms)} ms`;
  const cut = (s: string) => (short ? trim(s) : s);
  if (ms < 1000) return `${cut((ms / 1000).toFixed(2))} s`;
  if (ms < 60_000) return `${cut((ms / 1000).toPrecision(3))} s`;
  const m = Math.floor(ms / 60_000);
  if (m < 60) return `${m}m ${Math.floor((ms % 60_000) / 1000)}s`;
  return `${Math.floor(m / 60)}h ${m % 60}m`;
}

/** The time between two instants, or `running` when the end is not known. */
export function took(from: number, to: number | null | undefined): string {
  return isNum(to) ? duration(to - from) : 'running';
}

const pad = (n: number, w = 2) => String(n).padStart(w, '0');

/** 14:02:11 */
export function clock(t: number): string {
  const d = new Date(t);
  return `${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}

/** 14:02:11.384 */
export function clockMs(t: number): string {
  return `${clock(t)}.${pad(new Date(t).getMilliseconds(), 3)}`;
}

/** 2026-12-03 14:02:11: local time, for a title. */
export function dateTime(t: number | null | undefined): string {
  if (!isNum(t)) return dash;
  const d = new Date(t);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${clock(t)}`;
}

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

/** The start of a row: `14:02:11` today, `Dec 2 14:02` before, `2025-12-02` in another year. */
export function started(t: number, now = Date.now()): string {
  const d = new Date(t);
  const n = new Date(now);
  if (sameDay(d, n)) return clock(t);
  if (d.getFullYear() === n.getFullYear()) return `${MONTHS[d.getMonth()]} ${d.getDate()} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

/** A label of the time axis: `20:00`, `yesterday 20:00`, `Dec 2 20:00`, `Dec 2`, `2025`. */
export function axisLabel(t: number, bucketMs: number, now = Date.now()): string {
  const d = new Date(t);
  const n = new Date(now);
  const hm = `${pad(d.getHours())}:${pad(d.getMinutes())}${bucketMs < 60_000 ? `:${pad(d.getSeconds())}` : ''}`;
  if (bucketMs >= 365 * 86_400_000) return String(d.getFullYear());
  if (bucketMs >= 86_400_000) return `${MONTHS[d.getMonth()]} ${d.getDate()}`;
  if (sameDay(d, n)) return hm;
  const y = new Date(now - 86_400_000);
  if (sameDay(d, y)) return `yesterday ${hm}`;
  return `${MONTHS[d.getMonth()]} ${d.getDate()} ${hm}`;
}

/** `30 minutes`, `hour`, `6 hours`, `day`: the width of a bar in words (for "failed part of each ..."). */
export function bucketWords(ms: number): string {
  const units: [number, string][] = [[365 * 86_400_000, 'year'], [86_400_000, 'day'], [3_600_000, 'hour'], [60_000, 'minute'], [1000, 'second']];
  for (const [u, name] of units) {
    if (ms >= u && ms % u === 0) {
      const n = ms / u;
      return n === 1 ? name : `${n} ${name}s`;
    }
  }
  return `${ms} ms`;
}

/** 412 MB */
export function bytes(b: number | null | undefined): string {
  if (!isNum(b)) return dash;
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  while (b >= 1000 && i < units.length - 1) {
    b /= 1000;
    i++;
  }
  return `${i ? trim(b.toPrecision(3)) : b} ${units[i]}`;
}

/** 9.2% */
export function percent(part: number, whole: number): string {
  if (!whole) return dash;
  const p = (part / whole) * 100;
  if (p > 0 && p < 0.1) return '<0.1%';
  return `${trim(p.toFixed(p >= 10 ? 0 : 1))}%`;
}

/** `trace` for 1, `traces` for any other count: the word after a number. */
export function plural(n: number, one: string): string {
  return n === 1 ? one : `${one}s`;
}

/** The number of words of a text (for "Show all 2,140 words"). */
export function words(text: string): number {
  return text.split(/\s+/).filter(Boolean).length;
}
