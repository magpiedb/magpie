// The numbers of the EC2 run, from the files that bench/ec2/aws.sh fetched, and the cost by the AWS price list.
//   node bench/ec2/summary.mjs <out dir> <state.env> > summary.json
// Prices (AWS Price List API, us-east-1, read on 2026-12-05): m7gd.2xlarge Linux on demand 0.4271 USD/h; gp3
// 0.08 USD per GB-month; an in-use public IPv4 address 0.005 USD/h; S3 Standard 0.005 USD per 1,000 PUT, COPY, POST
// or LIST requests and 0.0004 USD per 1,000 GET and other requests; DELETE free. Data transfer inside the region: 0.
import fs from 'node:fs';
import path from 'node:path';

const [out, stateFile] = process.argv.slice(2);
const state = Object.fromEntries(fs.readFileSync(stateFile, 'utf8').split('\n').filter((l) => l.includes('=')).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
const read = (f) => (fs.existsSync(path.join(out, f)) ? fs.readFileSync(path.join(out, f), 'utf8') : null);
const env = (f) => Object.fromEntries((read(f) ?? '').split('\n').filter((l) => l.includes('=')).map((l) => [l.slice(0, l.indexOf('=')), l.slice(l.indexOf('=') + 1)]));
const PRICE = { instanceHour: 0.4271, gp3GbMonth: 0.08, ipv4Hour: 0.005, tier1: 0.005 / 1000, tier2: 0.0004 / 1000, hoursPerMonth: 730 };
const tiers = (w) => w ? { tier1: w.put + w.multipartParts + w.multipartCalls + w.list + w.other, tier2: w.get + w.head, deletes: w.delete + w.deleteBatches, failed: w.failed } : null;
const add = (a, b) => ({ tier1: a.tier1 + (b?.tier1 ?? 0), tier2: a.tier2 + (b?.tier2 ?? 0), deletes: a.deletes + (b?.deletes ?? 0), failed: a.failed + (b?.failed ?? 0) });

// ---------- step 1 ----------
const run = JSON.parse(read('s3-real-run.json') ?? 'null');
const step1 = run && {
  ok: run.ok, passed: run.passed, failed: run.failed, notRun: run.notRun, timeScale: run.timeScale, crashKills: run.crashKills,
  keyCheck: run.keyCheck, cleanup: run.cleanup, billedRequests: run.billedRequests, awsCliCalls: run.awsCliCalls,
  wire: run.wire, requests: tiers(run.wire), seconds: Number(env('s3-run.time').seconds),
  exit: env('s3-run.exit').exit,
  tests: run.tests?.map((t) => ({ test: t.test, result: t.result, seconds: t.seconds })),
  crashLoop: run.tests?.find((t) => t.test === 'crash_loop')?.counts ?? null,
};

// ---------- step 2 ----------
const steps = (read('user-run.jsonl') ?? '').split('\n').filter(Boolean).map((l) => JSON.parse(l));
const by = (s) => steps.filter((x) => x.step === s);
const one = (s) => by(s).at(-1) ?? null;
const check = (s) => {
  const c = one(`check-${s}`);
  if (!c) return null;
  return {
    ok: c.ok, count: c.count, waitedForCountMs: c.waitedForCountMs, problems: c.problems,
    queries: Object.fromEntries(Object.entries(c.queries ?? {}).map(([q, v]) => [q, { right: v.answersRight, wrong: v.answersWrong, coldMs: v.coldMs, p50Ms: v.warmP50Ms, p99Ms: v.warmP99Ms }])),
    export: c.export ? { exported: c.export.exported, equal: c.export.equal, different: c.export.different, missing: c.export.missing, notInData: c.export.notInData, twice: c.export.twice, seconds: c.export.seconds, spansPerSecond: c.export.spansPerSecond, changedByTheMapping: c.export.dataValuesChangedByTheMapping } : null,
  };
};
const wireOf = (s) => one(s)?.storage?.wire ?? null;
const w1run1 = tiers(wireOf('w1-storage-after-queries'));
const w1run2 = tiers(wireOf('w1-storage-at-the-end'));
const w2 = tiers(wireOf('w2-storage-at-the-end'));
const r1 = one('r1-storage-at-the-end')?.storage ?? null;
const r1wire = tiers(r1?.wire);
const zero = { tier1: 0, tier2: 0, deletes: 0, failed: 0 };
const step2requests = [w1run1, w1run2, w2, r1wire].reduce((a, b) => add(a, b), zero);
const replay = ['proto', 'json', 'grpc'].map((t) => one(`replay-${t}`)).filter(Boolean);
const replaySpans = replay.reduce((a, r) => a + r.accepted, 0), replayMs = replay.reduce((a, r) => a + r.wallMs, 0), replayBytes = replay.reduce((a, r) => a + r.sourceBytes, 0);
const step2 = {
  exit: env('user-run.exit').exit,
  setup: one('setup'),
  w1Start: one('w1-start'), sdk: one('sdk-to-w1'), sdkDelete: one('sdk-delete-on-w1'),
  replay, replayTotal: { spans: replaySpans, wallMs: replayMs, spansPerSecond: Math.floor(replaySpans / (replayMs / 1000)), sourceMBPerSecond: Math.round(replayBytes / 1e6 / (replayMs / 1000) * 100) / 100 },
  uploaded: one('w1-uploaded') && { allCommitsInTheBucketMsAfterTheLastSend: one('w1-uploaded').allCommitsInTheBucketMsAfterTheLastSend, uploads: one('w1-uploaded').storage?.uploads, uploadedFiles: one('w1-uploaded').storage?.uploadedFiles, uploadedBytes: one('w1-uploaded').storage?.uploadedBytes },
  checks: Object.fromEntries(['w1', 'w1-restarted', 'r1', 'w2', 'r1-after-new-writer'].map((s) => [s, check(s)])),
  w1Stop: one('w1-stop'), w1Restart: one('w1-restart'), r1Start: one('r1-start'), followerLag: one('follower-lag'),
  w1Stop2: one('w1-stop-2'), w2FirstTry: one('w2-first-try'), w2ColdStart: one('w2-cold-start'), w2Writes: one('w2-writes'),
  r1Reader: r1 && { requests: r1.requests, fetchedBytes: r1.fetchedBytes, notFound: r1.notFound, retries: r1.retries, cache: r1.cache, refreshes: r1.refreshes },
  stops: { r1: one('r1-stop'), w2: one('w2-stop') },
  localDiskBytes: one('local-disk-bytes'), bucketAtTheEnd: one('bucket')?.bucketAtTheEnd ?? null,
  s3Requests: { w1FirstRun: w1run1, w1SecondRun: w1run2, w2, r1: r1wire, total: step2requests,
    note: 'counted by each server in its status (wire). The writers: at their last look, equal to the request line each printed at its stop (journal). The reader: at its last look before its stop (a stopped reader prints no request line). wire also counts the instance-metadata requests of the role (1 PUT and 2 GET per credential fetch, object_store builder.rs uses the same connector): those are free, so the USD are an upper bound' },
  fail: one('fail'),
};

// ---------- cost ----------
const hours = state.LAUNCHED && state.TERMINATED ? (Date.parse(state.TERMINATED) - Date.parse(state.LAUNCHED)) / 3.6e6 : null;
const s1 = step1?.requests ?? zero;
const cli = step1?.awsCliCalls ?? 0;
const reqUsd = (s1.tier1 + cli + step2requests.tier1) * PRICE.tier1 + (s1.tier2 + step2requests.tier2) * PRICE.tier2;
const cost = hours === null ? { note: 'not terminated yet' } : {
  instanceHours: Math.round(hours * 10000) / 10000,
  instanceUsd: Math.round(hours * PRICE.instanceHour * 10000) / 10000,
  ebsGp3Usd: Math.round(30 * PRICE.gp3GbMonth * hours / PRICE.hoursPerMonth * 10000) / 10000,
  publicIpv4Usd: Math.round(hours * PRICE.ipv4Hour * 10000) / 10000,
  s3Requests: { step1Tier1: s1.tier1, step1Tier2: s1.tier2, step1AwsCliCalls: cli, step2Tier1: step2requests.tier1, step2Tier2: step2requests.tier2, usd: Math.round(reqUsd * 10000) / 10000 },
  dataTransferUsd: 0,
  totalUsd: Math.round((hours * (PRICE.instanceHour + PRICE.ipv4Hour) + 30 * PRICE.gp3GbMonth * hours / PRICE.hoursPerMonth + reqUsd) * 10000) / 10000,
  prices: PRICE,
  notIn: 'S3 storage (at most 1.18 GB of step 2 for about 10 minutes: 0.023 USD per GB-month, under 0.0001 USD), the AWS CLI calls of the deploy, the fetch, the listings at the end of step 2 and the cleanup (not counted), Systems Manager Run Command (no charge)',
};

console.log(JSON.stringify({ run: state.RUN, mainSha: state.MAIN_SHA, ami: state.AMI, launched: state.LAUNCHED, terminated: state.TERMINATED ?? null, machine: env('machine.env'), step1, step2, cost }, null, 1));
