// Real OpenTelemetry traffic to a running magpie-server, through the standard OTel JS exporters (OTLP protobuf over
// HTTP, OTLP JSON over HTTP, OTLP over gRPC). Two modes:
//
//   node replay.mjs sdk --runs <k> [--word-prefix <letters>]
//     Fake agent runs made with the SDK itself (TracerProvider, BatchSpanProcessor), k per exporter, as run.mjs makes
//     them. Then each is found again through the HTTP API: by a word of its prompt, its 4 spans, their kinds, the
//     failed tool call, its user. Prints one JSON line: the trace ids and users (for a delete), the checks.
//
//   node replay.mjs bench --data <data/profile> --transport proto|json|grpc [--part k --parts n] [--batch 512] [--inflight 4]
//     The spans of a benchmark data set (bench/gen.mjs), handed to the exporter as the SDK's span processor does
//     (batches of `--batch` spans). Trace t of the file (0, 1, 2, ...) goes over transport ['proto','json','grpc'][t % 3],
//     by worker floor(t / 3) % parts. What the server makes of a span: mapping.mjs. Prints one JSON line of counts.
//
// The server: MAGPIE_HTTP (default https://localhost:4318), MAGPIE_GRPC (default localhost:4317). Keys come from the
// environment, never from the command line: OTEL_EXPORTER_OTLP_HEADERS (the write key, as an app sets it),
// MAGPIE_READ_KEY (the checks of `sdk`). TLS: OTEL_EXPORTER_OTLP_CERTIFICATE and NODE_EXTRA_CA_CERTS (a test CA).
import { createReadStream } from 'node:fs';
import { createInterface } from 'node:readline';
import { randomBytes } from 'node:crypto';
import { context, trace, SpanKind, SpanStatusCode } from '@opentelemetry/api';
import { TracerProvider, BatchSpanProcessor } from '@opentelemetry/sdk-trace';
import { resourceFromAttributes } from '@opentelemetry/resources';
import { OTLPTraceExporter as ProtoExporter } from '@opentelemetry/exporter-trace-otlp-proto';
import { OTLPTraceExporter as JsonExporter } from '@opentelemetry/exporter-trace-otlp-http';
import { OTLPTraceExporter as GrpcExporter } from '@opentelemetry/exporter-trace-otlp-grpc';
import { readableSpan } from './mapping.mjs';

const [mode, ...rest] = process.argv.slice(2);
const opt = {};
for (let i = 0; i < rest.length; i += 2) opt[rest[i].replace(/^--/, '')] = rest[i + 1];
const http = process.env.MAGPIE_HTTP ?? 'https://localhost:4318';
const grpc = process.env.MAGPIE_GRPC ?? 'localhost:4317';
const TIMEOUT = 60_000;
const makers = {
  proto: () => new ProtoExporter({ url: `${http}/v1/traces`, timeoutMillis: TIMEOUT, concurrencyLimit: 1000 }),
  json: () => new JsonExporter({ url: `${http}/v1/traces`, timeoutMillis: TIMEOUT, concurrencyLimit: 1000 }),
  // gzip on gRPC, as run.mjs; the HTTP exporters send without compression (their default).
  grpc: () => new GrpcExporter({ url: `https://${grpc}`, compression: 'gzip', timeoutMillis: TIMEOUT, concurrencyLimit: 1000 }),
};
const TRANSPORTS = ['proto', 'json', 'grpc'];

function fail(msg) {
  console.error(`replay: FAIL: ${msg}`);
  process.exit(1);
}

async function api(path, body) {
  const headers = { authorization: `Bearer ${process.env.MAGPIE_READ_KEY}` };
  const r = body === undefined
    ? await fetch(http + path, { headers })
    : await fetch(http + path, { method: 'POST', headers: { ...headers, 'content-type': 'application/json' }, body: JSON.stringify(body) });
  if (r.status !== 200) fail(`${path} -> HTTP ${r.status}`);
  return r.json();
}

// ---------- sdk: agent runs made by the SDK ----------
const messages = (role, text) => JSON.stringify([{ role, parts: [{ type: 'text', content: text }] }]);
function agentRun(tracer, word, user) {
  const agent = tracer.startSpan('invoke_agent support', {
    attributes: { 'gen_ai.operation.name': 'invoke_agent', 'gen_ai.agent.name': 'support', 'user.id': user, 'gen_ai.conversation.id': `conv-${word}` },
  });
  const ctx = trace.setSpan(context.active(), agent);
  const chat = (prompt, answer, tin, tout) => {
    tracer.startSpan('chat fake-model', {
      kind: SpanKind.CLIENT,
      attributes: {
        'gen_ai.operation.name': 'chat', 'gen_ai.provider.name': 'fake', 'gen_ai.request.model': 'fake-model-1',
        'gen_ai.usage.input_tokens': tin, 'gen_ai.usage.output_tokens': tout,
        'gen_ai.input.messages': messages('user', prompt), 'gen_ai.output.messages': messages('assistant', answer),
      },
    }, ctx).end();
  };
  chat(`My ${word} order never arrived.\nCan you check it?`, 'Let me look up the order.', 120, 15);
  const tool = tracer.startSpan('execute_tool lookup_order', {
    attributes: { 'gen_ai.operation.name': 'execute_tool', 'gen_ai.tool.name': 'lookup_order', 'gen_ai.tool.call.arguments': '{"order_id":"A-17"}' },
  }, ctx);
  tool.recordException(new Error('orders API timed out'));
  tool.setStatus({ code: SpanStatusCode.ERROR, message: 'orders API timed out' });
  tool.end();
  chat('The lookup failed. What now?', 'Sorry, please try again later.', 200, 25);
  agent.end();
  return agent.spanContext().traceId;
}

async function sdk() {
  const runs = Number(opt.runs ?? 10);
  const prefix = opt['word-prefix'] ?? 'zzsdk';
  const letters = () => [...randomBytes(10)].map((b) => String.fromCharCode(97 + (b % 26))).join('');
  const sent = [];
  const t0 = performance.now();
  for (const name of TRANSPORTS) {
    const provider = new TracerProvider({
      resource: resourceFromAttributes({ 'service.name': `sdk-${name}`, 'deployment.environment.name': 'ec2-test' }),
      spanProcessors: [new BatchSpanProcessor({ exporter: makers[name]() })],
    });
    const tracer = provider.getTracer('magpie-ec2-test', '1.0.0');
    for (let i = 0; i < runs; i++) {
      const word = prefix + letters();
      const user = `sdk-user-${name}`;
      sent.push({ name, word, user, traceId: agentRun(tracer, word, user) });
    }
    await provider.forceFlush();
    await provider.shutdown();
  }
  const sendMs = performance.now() - t0;
  // Searchable after the next commit (0.5 s by default): wait for the last one, then check each.
  const t1 = performance.now();
  for (let i = 0; i < 300; i++) {
    const { spans } = await api('/v1/search', { filter: { text: { words: sent.at(-1).word } } });
    if (spans.length) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  const visibleMs = performance.now() - t1;
  let ok = 0;
  const why = [];
  for (const s of sent) {
    const hits = (await api('/v1/search', { filter: { text: { words: s.word } } })).spans;
    const { spans } = await api(`/v1/traces/${s.traceId}`);
    const kinds = spans.map((x) => x.kind).sort().join(',');
    const tool = spans.find((x) => x.kind === 'tool_call');
    const good = hits.length === 1 && hits[0].traceId === s.traceId && spans.length === 4 &&
      kinds === 'agent_run,model_generation,model_generation,tool_call' && tool?.status === 'error' && tool?.error === 'orders API timed out' &&
      spans.find((x) => x.kind === 'agent_run')?.userId === s.user && spans.every((x) => x.service === `sdk-${s.name}`);
    if (good) ok++;
    else if (why.length < 5) why.push(`${s.name}: hits ${hits.length}, spans ${spans.length}, kinds ${kinds}`);
  }
  const users = [...new Set(sent.map((s) => s.user))];
  const found = {};
  for (const u of users) found[u] = (await api('/v1/traces/find', { filter: { userId: u }, limit: 0 })).count;
  const out = { mode: 'sdk', runsPerExporter: runs, traces: sent.length, spans: sent.length * 4, tracesChecked: ok, sendMs: Math.round(sendMs), visibleAfterFlushMs: Math.round(visibleMs), users, tracesFoundPerUser: found, traceIds: sent.map((s) => s.traceId), why };
  console.log(JSON.stringify(out));
  if (ok !== sent.length) process.exit(1);
}

// ---------- bench: the spans of a data set ----------
async function bench() {
  const data = opt.data ?? fail('--data');
  const transport = opt.transport;
  if (!TRANSPORTS.includes(transport)) fail('--transport proto|json|grpc');
  const part = Number(opt.part ?? 0), parts = Number(opt.parts ?? 1);
  const batchSize = Number(opt.batch ?? 512), inflight = Number(opt.inflight ?? 4);
  const exporter = makers[transport]();
  const resource = resourceFromAttributes({ 'service.name': `bench-${data.split('/').filter(Boolean).at(-1)}`, 'deployment.environment.name': 'ec2-test' });
  const scope = { name: 'magpie-ec2-replay', version: '1.0.0' };

  let t = -1, last = null, take = false;
  const seen = new Set();
  let batch = [], pending = new Set();
  const n = { traces: 0, spans: 0, accepted: 0, failedSpans: 0, failedBatches: 0, batches: 0, sourceBytes: 0 };
  const errors = new Map();
  const send = (spans) => {
    n.batches++;
    const p = new Promise((resolve) => exporter.export(spans, (r) => {
      if (r.code === 0) n.accepted += spans.length;
      else {
        n.failedBatches++;
        n.failedSpans += spans.length;
        const k = String(r.error?.code ?? r.error?.name ?? 'error');
        errors.set(k, (errors.get(k) ?? 0) + 1);
      }
      resolve();
    }));
    pending.add(p);
    p.then(() => pending.delete(p));
  };
  const t0 = performance.now();
  const lines = createInterface({ input: createReadStream(`${data}/spans.ndjson`), crlfDelay: Infinity });
  for await (const line of lines) {
    if (!line) continue;
    const id = line.slice(12, 44); // {"traceId":"<32 hex>", the first field of every line of bench/gen.mjs
    if (!line.startsWith('{"traceId":"') || !/^[0-9a-f]{32}$/.test(id)) fail('a line that does not start with its traceId');
    if (id !== last) {
      if (seen.has(id)) fail('the spans of a trace are not next to each other in the file');
      seen.add(id);
      last = id;
      t++;
      take = TRANSPORTS[t % 3] === transport && Math.floor(t / 3) % parts === part;
      if (take) n.traces++;
    }
    if (!take) continue;
    const s = JSON.parse(line);
    n.spans++;
    n.sourceBytes += Buffer.byteLength(line) + 1;
    batch.push(readableSpan(s, resource, scope));
    if (batch.length === batchSize) {
      send(batch);
      batch = [];
      while (pending.size >= inflight) await Promise.race(pending);
    }
  }
  if (batch.length) send(batch);
  await Promise.all(pending);
  const seconds = (performance.now() - t0) / 1000;
  await exporter.shutdown();
  console.log(JSON.stringify({ mode: 'bench', transport, part, parts, batchSize, inflight, ...n, seconds: Number(seconds.toFixed(3)), errors: Object.fromEntries(errors) }));
  if (n.failedSpans) process.exit(1);
}

if (mode === 'sdk') await sdk();
else if (mode === 'bench') await bench();
else fail('usage: node replay.mjs sdk|bench ... (see the head of this file)');
