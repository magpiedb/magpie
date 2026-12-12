// The summary strip of the trace list (Paper, "Viewer — Trace list"): failed, typical time, the slow 1 in 20,
// tokens, cost, and the bars of traces per time bucket with their failed part. Every number is from
// `POST /v1/traces/stats` (crates/server/src/stats.rs).

import { m } from 'motion/react';
import { axisLabel, bucketWords, compact, dash, dateTime, duration, int, nanos, percent, plural } from '../lib/format';
import type { TraceStats } from '../lib/types';

export function Summary({ stats, title, endsNow }: { stats: TraceStats; title: string; endsNow: boolean }) {
  const s = stats;
  const items: { value: string; label: string; red?: boolean; tip?: string; id: string }[] = [
    { id: 'failed', value: int(s.failed), label: `failed · ${percent(s.failed, s.scanned)}`, red: s.failed > 0, tip: 'Traces with at least one failed span' },
    { id: 'typical', value: duration(s.durationP50Ms, true), label: 'typical time', tip: 'The median duration of the traces that ended (half took longer)' },
    { id: 'slow', value: duration(s.durationP95Ms, true), label: '1 in 20 took longer', tip: 'The 95th percentile of the durations' },
    { id: 'tokens', value: compact(s.inputTokens + s.outputTokens), label: 'tokens used', tip: `${int(s.inputTokens)} in, ${int(s.outputTokens)} out` },
    { id: 'cost', value: s.costNanos ? nanos(s.costNanos) : dash, label: 'total cost', tip: s.costNanos ? undefined : 'No span of these traces has a cost (the server computes one with --prices)' },
  ];
  return (
    <section className="flex flex-wrap items-end justify-between gap-x-10 gap-y-6 pt-9 pb-7" aria-label="Summary">
      <div className="flex flex-col gap-3.5">
        <p className="text-[13px] leading-4 font-medium text-muted" data-testid="summary-title">
          {title}
        </p>
        <dl className="flex flex-wrap items-start gap-x-[52px] gap-y-4">
          {items.map((it) => (
            <div key={it.id} className="flex flex-col-reverse gap-1" title={it.tip}>
              <dt className="text-[13px] leading-4 text-muted">{it.label}</dt>
              <dd data-testid={`stat-${it.id}`} className={`font-display text-[28px] leading-8 font-bold tracking-[-0.02em] ${it.red ? 'text-fail' : 'text-ink'}`}>{it.value}</dd>
            </div>
          ))}
        </dl>
      </div>
      {s.buckets.length > 0 && s.bucketMs ? <Bars stats={s} endsNow={endsNow} /> : null}
    </section>
  );
}

/** The chart of the design: 48 bars of 7 px with 4 px between them (524 px). Fewer buckets: fewer bars, as wide. */
const W = 524;
const H = 44;
const GAP = 4;
const BAR = 7;

/** Traces per bucket, the failed part on top in red. */
export function Bars({ stats, endsNow }: { stats: TraceStats; endsNow: boolean }) {
  const b = stats.buckets;
  const n = b.length;
  const bw = Math.max(1, Math.min(BAR, (W - GAP * (n - 1)) / n));
  const width = Math.round(n * bw + GAP * (n - 1));
  const max = Math.max(1, ...b.map((x) => x.count));
  const step = stats.bucketMs!;
  const now = Date.now();
  // Four labels (the first bucket, a third, two thirds, the end of the window); two when the bars are few.
  const at = (n >= 12 ? [0, Math.round(n / 3), Math.round((2 * n) / 3)] : [0]).map((i) => b[Math.min(i, n - 1)].at);
  const end = stats.to ?? b[n - 1].at + step;
  const labels = [...at.map((t) => axisLabel(t, step, now)), endsNow ? 'now' : axisLabel(end, step, now)];
  return (
    <figure className="flex flex-col items-end gap-1.5" aria-label={`Traces per ${bucketWords(step)}`} data-testid="bars">
      <svg width={width} height={H} viewBox={`0 0 ${width} ${H}`} className="max-w-full" role="img" aria-label={`Traces per ${bucketWords(step)}, failed part in red`}>
        {b.map((x, i) => {
          const h = x.count ? Math.max(2, (x.count / max) * H) : 1;
          const red = x.failed ? Math.min(h, Math.max(2, (x.failed / x.count) * h)) : 0;
          const left = i * (bw + GAP);
          return (
            <m.g key={x.at} initial={{ opacity: 0 }} animate={{ opacity: 1 }} transition={{ duration: 0.25, delay: Math.min(i, 60) * 0.006 }}>
              <title>{`${dateTime(x.at)}: ${int(x.count)} ${plural(x.count, 'trace')}, ${int(x.failed)} failed`}</title>
              <rect x={left} y={H - h} width={bw} height={h} rx={1} className={x.count ? 'fill-bar' : 'fill-line'} />
              {red ? <rect x={left} y={H - h} width={bw} height={red} className="fill-fail" /> : null}
            </m.g>
          );
        })}
      </svg>
      <div className="flex justify-between font-mono text-[11px] leading-[14px] text-muted" style={{ width: Math.max(width, n >= 12 ? 240 : 160), maxWidth: '100%' }}>
        {labels.map((l, i) => (
          <span key={i}>{l || dash}</span>
        ))}
      </div>
      <figcaption className="flex items-center gap-1.5 pt-1 text-[12px] leading-4 text-muted">
        <span className="h-2 w-2 shrink-0 rounded-[2px] bg-fail" />
        failed part of each {bucketWords(step)}
      </figcaption>
    </figure>
  );
}
