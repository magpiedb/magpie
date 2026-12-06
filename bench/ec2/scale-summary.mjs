// The numbers of the scale run, from the files that bench/ec2/aws.sh fetched, and the cost by the AWS price list.
//   node bench/ec2/scale-summary.mjs <out dir> <state.env> <sha12> <USD per instance hour> > summary.json
// The instance price is the answer of the Price List API for the type (prices.tsv of the run). Other prices (AWS
// Price List API, us-east-1, read on 2026-12-05): gp3 0.08 USD per GB-month; an in-use public IPv4 address 0.005
// USD/h; S3 Standard 0.005 USD per 1,000 PUT, COPY, POST or LIST and 0.0004 USD per 1,000 GET. Data transfer inside
// the region: 0.
import fs from 'node:fs';
import path from 'node:path';

const [out, stateFile, code, hourUsd] = process.argv.slice(2);
const kv = (t) => Object.fromEntries((t ?? '').split('\n').filter((l) => l.includes('=')).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
const read = (f) => (fs.existsSync(path.join(out, f)) ? fs.readFileSync(path.join(out, f), 'utf8') : null);
const json = (f) => { const t = read(f); return t === null ? null : JSON.parse(t); };
const state = kv(fs.readFileSync(stateFile, 'utf8'));
const lines = (read(`scale-run-${code}.jsonl`) ?? '').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const r3 = (x) => (x === null || x === undefined ? null : Math.round(x * 1000) / 1000);

// One step: what the brief asks for, from the result of `magpie-scale run` and the two reopens.
const step = (name) => {
  const r = json(`scale-${name}-${code}.json`);
  const l = lines.filter((x) => x.step === name).at(-1) ?? null;
  if (!r) return l;
  if (r.aborted) return { name, aborted: r.aborted, peak_anon_mb: r.peak_anon_mb ?? null, line: l };
  const q = Object.fromEntries(Object.entries(r.queries ?? {}).map(([k, v]) => [k, {
    ok: v.ok, cold_ms: v.cold_ms, warm_median_ms: v.warm_median_ms, warm_max_ms: Math.max(...v.warm_ms), runs: v.warm_ms.length + 1,
  }]));
  const mix = r.concurrency && { threads: r.concurrency.threads, seconds: r.concurrency.seconds, queries: r.concurrency.total_queries,
    qps: r.concurrency.qps, failures: r.concurrency.failures, per_query: r.concurrency.per_query };
  return {
    name, ok: l?.ok ?? null, spans: r.truth.spans, traces: r.truth.traces, raw_bytes: r.raw_bytes, threads: r.flags.threads,
    heap_mb: r.flags.heap_mb, commit_mb: r.flags.commit_mb, zstd_level: r.flags.zstd_level, docstore_block_bytes: r.flags.docstore_block_bytes,
    load: { seconds: r3(r.ingest_seconds), spans_per_s: Math.floor(r.ingest_spans_per_sec), mib_per_s: r3(r.ingest_mb_per_sec),
      mb_per_s: r3(r.raw_bytes / 1e6 / r.ingest_seconds), commits: r.commits?.n, commit_p50_ms: r3(r.commits?.p50_ms), commit_max_ms: r3(r.commits?.max_ms) },
    disk: { file_bytes: r.disk_bytes, file_bytes_per_span: r3(r.disk_bytes / r.truth.spans), du_allocated: l?.du_alloc ?? null,
      allocated_bytes_per_span: l ? r3(l.du_alloc / r.truth.spans) : null, du_apparent: l?.du_apparent ?? null, files: l?.files ?? null,
      over_raw: r3(r.disk_over_raw), span_segments: r.segments, max_during_load_gib: r3(Math.max(...(r.samples ?? []).map((s) => s.disk_gb))) },
    memory: { peak_anon_mb_load: r.peak_anon_mb_ingest ?? null, peak_anon_mb: r.peak_anon_mb ?? null, peak_rss_mb_with_mapped_files: r.peak_rss_mb,
      time_max_rss_kb: l?.time_max_rss_kb ?? null },
    counts_ok: r.counts?.ok, queries_ok: Object.values(r.queries ?? {}).every((v) => v.ok), queries: q, mix,
    reopen: l && { cold: l.reopen_cold, warm: l.reopen_warm, allocated_after: l.du_alloc_after_reopen },
    // the same load when it had written each 100 M spans (the samples of the watchdog, every 10 s; the file bytes of
    // the folder at that moment, merges running), the rate between those points, and the commits by tenths
    on_the_way: (r.samples ?? []).length ? Array.from({ length: 10 }, (_, i) => (i + 1) * r.truth.spans / 10).map((n) => {
      const s = r.samples.find((x) => x.spans >= n);
      return s && { spans: s.spans, t_s: s.t_s, mean_spans_per_s: Math.floor(s.spans / s.t_s), disk_gib: r3(s.disk_gb),
        file_bytes_per_span: Math.round(s.disk_gb * 2 ** 30 / s.spans), segments: s.segments, anon_mb: s.rss_mb };
    }) : [],
    spans_per_s_by_stage: (r.samples ?? []).length ? (() => {
      const at = (n) => (n === 0 ? { spans: 0, t_s: 0 } : r.samples.find((x) => x.spans >= n));
      const cuts = Array.from({ length: 11 }, (_, i) => i / 10 * r.truth.spans);
      return cuts.slice(1).map((c, i) => { const a = at(cuts[i]), b = at(c); return { from: a.spans, to: b.spans, spans_per_s: Math.floor((b.spans - a.spans) / (b.t_s - a.t_s)) }; });
    })() : null,
    commits_by_tenths: r.commits?.all_ms ? (() => {
      const c = r.commits.all_ms, n = c.length;
      return { total_s: r3(c.reduce((x, y) => x + y, 0) / 1000), share_of_load: r3(c.reduce((x, y) => x + y, 0) / 1000 / r.ingest_seconds),
        tenths: Array.from({ length: 10 }, (_, i) => { const t = c.slice(Math.floor(i * n / 10), Math.floor((i + 1) * n / 10)).sort((x, y) => x - y);
          return { n: t.length, median_ms: Math.round(t[t.length >> 1]), sum_s: Math.round(t.reduce((x, y) => x + y, 0) / 1000) }; }) };
    })() : null,
    all_spans_written_at_s: (r.samples ?? []).find((x) => x.spans >= r.truth.spans)?.t_s ?? null,
  };
};

// A load that was stopped (SIGKILL) writes no result: its numbers come from the progress lines of its log (one every
// 10 s: seconds, spans written, raw GiB, MiB/s and spans/s of the last 10 s, anonymous memory GiB, file GiB of the
// store, span segments), and its checks from `magpie-scale prefix` (scale-<name>-prefix-<sha12>.json).
const GIB = 2 ** 30;
const samplesOf = (name) => (read(`scale-${name}-${code}.log`) ?? '').split('\n').map((l) => l.match(
  /^\[\s*(\d+)s\] spans\s+(\d+) traces\s+(\d+) raw\s+([\d.]+) GB\s+(\d+) MB\/s\s+(\d+) spans\/s rss ([\d.]+) GB disk ([\d.]+) GB seg (\d+)/))
  .filter(Boolean).map((m) => ({ t_s: +m[1], spans: +m[2], traces: +m[3], raw_gib: +m[4], mib_s: +m[5], spans_s: +m[6], anon_gib: +m[7], disk_gib: +m[8], segments: +m[9] }));
const stopped = (name) => {
  const p = json(`scale-${name}-prefix-${code}.json`);
  const l = lines.filter((x) => x.step === `${name}-stopped`).at(-1) ?? null;
  const s = samplesOf(name);
  if (!p || !s.length) return null;
  const last = s.at(-1);
  const at = (n) => { const x = s.find((y) => y.spans >= n); return x && { ...x, mean_spans_per_s_from_start: Math.floor(x.spans / x.t_s),
    file_bytes_per_span: r3(x.disk_gib * GIB / x.spans) }; };
  const q = Object.fromEntries(Object.entries(p.queries ?? {}).map(([k, v]) => [k, {
    ok: v.ok, cold_ms: v.cold_ms, warm_median_ms: v.warm_median_ms, warm_max_ms: Math.max(...v.warm_ms), runs: v.warm_ms.length + 1, note: v.note }]));
  return {
    name, ok: l?.ok ?? null, stopped_at_spans: p.stopped_load.spans, traces: p.stopped_load.traces, raw_bytes: p.truth.raw_bytes,
    threads: p.flags.threads, planned_spans: p.flags.spans,
    load: { last_sample: last, mean_spans_per_s: Math.floor(last.spans / last.t_s), mean_mib_per_s: r3(last.raw_gib * 1024 / last.t_s),
      at_100m: at(1e8), at_300m: at(3e8), at_500m: at(5e8), at_800m: at(8e8),
      last_hour_spans_per_s: (() => { const b = s.find((y) => y.t_s >= last.t_s - 3600); return b ? Math.floor((last.spans - b.spans) / (last.t_s - b.t_s)) : null; })() },
    disk: { du_allocated: l?.du_alloc ?? null, allocated_bytes_per_span: l ? r3(l.du_alloc / p.stopped_load.spans) : null, du_apparent: l?.du_apparent ?? null,
      files: l?.files ?? null, allocated_over_raw: l ? r3(l.du_alloc / p.truth.raw_bytes) : null, max_span_segments_during_load: Math.max(...s.map((y) => y.segments)) },
    memory: { peak_anon_gib_load_10s_samples: Math.max(...s.map((y) => y.anon_gib)), check_peak_rss_mb_with_mapped_files: p.peak_rss_mb,
      check_time_max_rss_kb: +((read(`time-${name}-prefix-${code}.txt`) ?? '').match(/Maximum resident set size \(kbytes\): (\d+)/)?.[1] ?? NaN) || null },
    first_open_after_the_stop: p.first_open_after_the_stop, generator_seconds_of_the_truth: r3(p.generator_seconds),
    counts_ok: p.counts?.ok, queries_ok: Object.values(p.queries ?? {}).every((v) => v.ok), queries: q,
    mix: p.concurrency && { threads: p.concurrency.threads, seconds: p.concurrency.seconds, queries: p.concurrency.total_queries,
      qps: p.concurrency.qps, failures: p.concurrency.failures, per_query: p.concurrency.per_query },
    reopen: l && { cold: l.reopen_cold, warm: l.reopen_warm },
  };
};

const names = [...new Set(lines.map((l) => l.step))].filter((n) => !n.endsWith('-stopped'));
const steps = Object.fromEntries(names.map((n) => [n, step(n)]));
for (const n of [...new Set(lines.map((l) => l.step))].filter((n) => n.endsWith('-stopped'))) steps[n] = stopped(n.replace(/-stopped$/, ''));
const hours = state.LAUNCHED && state.TERMINATED ? (Date.parse(state.TERMINATED) - Date.parse(state.LAUNCHED)) / 3.6e6 : null;
const price = Number(hourUsd);
const cost = hours === null ? { note: 'not terminated yet' } : {
  instance_type: state.TYPE, instance_hours: r3(hours), instance_usd_per_hour: price, instance_usd: r3(hours * price),
  ebs_gp3_30gb_usd: r3(30 * 0.08 * hours / 730), public_ipv4_usd: r3(hours * 0.005),
  total_usd: r3(hours * (price + 0.005) + 30 * 0.08 * hours / 730),
  not_in: 'S3 requests of the code upload and the result fetch (under 100 requests, under 0.001 USD), S3 storage of the code (under 1 MB for hours), Systems Manager Run Command (no charge)',
};
console.log(JSON.stringify({ run: state.RUN, code, codes: read('../codes.txt'), machine: kv(read('machine.env')), build: kv(read(`build-${code}.env`)),
  generator_one_core: (({ mb_per_s, spans_per_s }) => ({ mib_per_s: r3(mb_per_s), spans_per_s: Math.floor(spans_per_s) }))(json(`gen-only-${code}.json`) ?? {}), steps, cost }, null, 1));
// The notes of the run (scale-run-<sha12>.notes) are not copied: they name the owner's budget. The timeline of the
// stop is in the findings section.
