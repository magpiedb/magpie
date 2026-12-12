// End-to-end test: a standard OpenTelemetry SDK sends a fake agent run to magpie-server, and the run is found
// again through the HTTP query API by a word from a prompt. One run per OTLP exporter: protobuf over HTTP,
// JSON over HTTP, gRPC. No real model is called: the spans and their GenAI attributes are made up here.
// The server runs with one store per tenant, API keys (made with `magpie-server keygen`) and TLS on both ports
// (a test CA made with the `openssl` command). The exporters get the key and the CA from the standard
// OTEL_EXPORTER_OTLP_HEADERS and OTEL_EXPORTER_OTLP_CERTIFICATE variables.
//
//   cargo build --release -p magpie-server && npm ci && node run.mjs
//   MAGPIE_SERVER=<path to binary> overrides the binary.

import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { appendFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import * as tls from 'node:tls';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { context, trace, SpanKind, SpanStatusCode } from '@opentelemetry/api';
import { TracerProvider, BatchSpanProcessor } from '@opentelemetry/sdk-trace';
import { resourceFromAttributes } from '@opentelemetry/resources';
import { OTLPTraceExporter as ProtoExporter } from '@opentelemetry/exporter-trace-otlp-proto';
import { OTLPTraceExporter as JsonExporter } from '@opentelemetry/exporter-trace-otlp-http';
import { OTLPTraceExporter as GrpcExporter } from '@opentelemetry/exporter-trace-otlp-grpc';

const here = dirname(fileURLToPath(import.meta.url));
const bin = process.env.MAGPIE_SERVER ?? join(here, '../../../target/release/magpie-server');
const dir = mkdtempSync(join(tmpdir(), 'magpie-e2e-'));

function fail(msg) {
  console.error(`e2e: FAIL: ${msg}`);
  process.exitCode = 1;
  throw new Error(msg);
}
function check(cond, msg) {
  if (!cond) fail(msg);
}

/** A new key: `{ key, line }` (the key file line is on stdout, the key on the last line of stderr). */
function keygen(tenant, rights) {
  const r = spawnSync(bin, ['keygen', '--tenant', tenant, '--rights', rights], { encoding: 'utf8' });
  check(r.status === 0, `keygen: ${r.stderr}`);
  const key = r.stderr.trim().split('\n').at(-1);
  check(/^mgp_[0-9a-f]{64}$/.test(key) && !r.stdout.includes(key.slice(4)), `keygen printed ${r.stdout} / ${r.stderr}`);
  return { key, line: r.stdout };
}

// A test CA, and a server certificate for localhost and 127.0.0.1 that it signed (as in a real setup; see README "TLS").
const openssl = (...args) => execFileSync('openssl', args, { cwd: dir, stdio: ['ignore', 'ignore', 'pipe'] });
writeFileSync(join(dir, 'ext.cnf'), 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n');
openssl('req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-keyout', 'ca.key', '-out', 'ca.pem', '-days', '2', '-subj', '/CN=magpie-e2e-ca');
openssl('req', '-newkey', 'rsa:2048', '-nodes', '-keyout', 'key.pem', '-out', 'leaf.csr', '-subj', '/CN=localhost');
openssl('x509', '-req', '-in', 'leaf.csr', '-CA', 'ca.pem', '-CAkey', 'ca.key', '-set_serial', '1', '-days', '2', '-extfile', 'ext.cnf', '-out', 'cert.pem');
const ca = readFileSync(join(dir, 'ca.pem'), 'utf8');
tls.setDefaultCACertificates([...tls.getCACertificates('default'), ca]); // for fetch()

const writer = keygen('e2e', 'read,write');
const keysFile = join(dir, 'keys.jsonl');
writeFileSync(keysFile, `# e2e keys\n${writer.line}`);
process.env.OTEL_EXPORTER_OTLP_HEADERS = `authorization=Bearer%20${writer.key}`;
process.env.OTEL_EXPORTER_OTLP_CERTIFICATE = join(dir, 'ca.pem');

// A made-up price table (dollars per million tokens): the server computes the cost of the model calls from it.
const pricesFile = join(dir, 'prices.json');
writeFileSync(pricesFile, JSON.stringify({ perMillionTokens: { 'fake-model-1': { input: 2, output: 10, cacheRead: 0.5 } } }));

// Port 0: the system picks free ports; the server prints them.
const server = spawn(
  bin,
  ['--tenants-dir', join(dir, 'tenants'), '--auth', 'keys', '--keys-file', keysFile, '--tls-cert', join(dir, 'cert.pem'), '--tls-key', join(dir, 'key.pem'),
    '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0', '--durability', 'os', '--prices', pricesFile],
  { stdio: ['ignore', 'inherit', 'pipe'] },
);
let log = '';
const exited = new Promise((resolve) => server.on('exit', (code, signal) => resolve({ code, signal })));
const addrs = await new Promise((resolve, reject) => {
  server.stderr.on('data', (d) => {
    log += d;
    process.stderr.write(d);
    const m = log.match(/https:\/\/([\d.]+:\d+) \(OTLP\/HTTP\), ([\d.]+:\d+) \(OTLP\/gRPC, TLS\)/);
    // Clients use the name, not the address: Node 25 refuses an IP address as the TLS server name (grpc-js sets it).
    if (m) resolve({ http: m[1].replace('127.0.0.1', 'localhost'), grpc: m[2].replace('127.0.0.1', 'localhost') });
  });
  server.on('exit', () => reject(new Error(`server exited early:\n${log}`)));
  setTimeout(() => reject(new Error('server did not start in 30 s')), 30_000);
});
const api = `https://${addrs.http}`;

/** POST to the query API. Returns `{ status, json }`. */
async function call(path, body, key = writer.key) {
  const headers = { 'content-type': 'application/json', ...(key && { authorization: `Bearer ${key}` }) };
  const r = await fetch(api + path, { method: 'POST', headers, body: JSON.stringify(body) });
  return { status: r.status, json: await r.json() };
}
async function post(path, body) {
  const { status, json } = await call(path, body);
  check(status === 200, `${path} ${JSON.stringify(body)} -> ${status} ${JSON.stringify(json)}`);
  return json;
}

const messages = (role, text) => JSON.stringify([{ role, parts: [{ type: 'text', content: text }] }]);

/** A fake agent run: an agent span, two model calls with prompts, a tool call that fails. Returns the trace id. */
function agentRun(tracer, word, user) {
  const agent = tracer.startSpan('invoke_agent support', {
    attributes: { 'gen_ai.operation.name': 'invoke_agent', 'gen_ai.agent.name': 'support', 'user.id': user, 'gen_ai.conversation.id': `conv-${word}` },
  });
  const ctx = trace.setSpan(context.active(), agent);
  const chat = (prompt, answer, tin, tout) => {
    const s = tracer.startSpan(
      'chat fake-model',
      {
        kind: SpanKind.CLIENT,
        attributes: {
          'gen_ai.operation.name': 'chat',
          'gen_ai.provider.name': 'fake',
          'gen_ai.request.model': 'fake-model-1',
          'gen_ai.usage.input_tokens': tin,
          'gen_ai.usage.output_tokens': tout,
          // a quarter of the input was read from the provider's cache; 5 of the output tokens were reasoning
          'gen_ai.usage.cache_read.input_tokens': tin / 4,
          'gen_ai.usage.reasoning.output_tokens': 5,
          'gen_ai.response.time_to_first_chunk': 0.25,
          'gen_ai.system_instructions': JSON.stringify([{ type: 'text', content: 'You are a support agent.' }]),
          'gen_ai.input.messages': messages('user', prompt),
          'gen_ai.output.messages': messages('assistant', answer),
        },
      },
      ctx,
    );
    s.end();
  };
  chat(`My ${word} order never arrived.\nCan you check it?`, 'Let me look up the order.', 120, 15);
  const tool = tracer.startSpan(
    'execute_tool lookup_order',
    { attributes: { 'gen_ai.operation.name': 'execute_tool', 'gen_ai.tool.name': 'lookup_order', 'gen_ai.tool.call.arguments': '{"order_id":"A-17"}' } },
    ctx,
  );
  tool.recordException(new Error('orders API timed out'));
  tool.setStatus({ code: SpanStatusCode.ERROR, message: 'orders API timed out' });
  tool.end();
  chat('The lookup failed. What now?', 'Sorry, please try again later.', 200, 25);
  agent.end();
  return agent.spanContext().traceId;
}

const exporters = {
  proto: () => new ProtoExporter({ url: `${api}/v1/traces` }),
  json: () => new JsonExporter({ url: `${api}/v1/traces` }),
  grpc: () => new GrpcExporter({ url: `https://${addrs.grpc}`, compression: 'gzip' }),
};
const words = { proto: 'kumquat', json: 'persimmon', grpc: 'rambutan' };

try {
  const sent = {};
  for (const [name, make] of Object.entries(exporters)) {
    const provider = new TracerProvider({
      resource: resourceFromAttributes({ 'service.name': `e2e-${name}`, 'deployment.environment.name': 'e2e' }),
      spanProcessors: [new BatchSpanProcessor({ exporter: make() })],
    });
    sent[name] = agentRun(provider.getTracer('magpie-e2e', '1.0.0'), words[name], `user-${name}`);
    await provider.forceFlush();
    await provider.shutdown();
  }

  for (const [name, traceId] of Object.entries(sent)) {
    // New spans become searchable at the next commit (every 0.5 s by default).
    let hits = [];
    for (let i = 0; i < 100 && hits.length === 0; i++) {
      hits = (await post('/v1/search', { filter: { text: { words: words[name] } } })).spans;
      if (hits.length === 0) await new Promise((r) => setTimeout(r, 100));
    }
    check(hits.length === 1 && hits[0].traceId === traceId, `${name}: search for "${words[name]}" found ${JSON.stringify(hits)}, want trace ${traceId}`);
    // A word after the line break in the prompt is its own word.
    const after = await post('/v1/count', { filter: { text: { phrase: 'can you check it' }, traceId } });
    check(after.count === 1, `${name}: phrase after a line break: ${JSON.stringify(after)}`);

    const { spans } = await (await fetch(`${api}/v1/traces/${traceId}`, { headers: { authorization: `Bearer ${writer.key}` } })).json();
    check(spans.length === 4, `${name}: trace has ${spans.length} spans`);
    const byKind = Object.groupBy(spans, (s) => s.kind);
    check(byKind.agent_run?.length === 1 && byKind.model_generation?.length === 2 && byKind.tool_call?.length === 1, `${name}: kinds ${Object.keys(byKind)}`);
    const tool = byKind.tool_call[0];
    check(tool.status === 'error' && tool.error === 'orders API timed out', `${name}: tool error ${tool.status} ${tool.error}`);
    check(tool.events?.[0]?.attributes?.['exception.message'] === 'orders API timed out', `${name}: exception event ${JSON.stringify(tool.events)}`);
    check(byKind.model_generation.every((s) => s.model === 'fake-model-1' && s.input.startsWith('system: You are a support agent.')), `${name}: model spans`);
    check(spans.every((s) => s.service === `e2e-${name}` && s.environment === 'e2e'), `${name}: service and environment`);

    const found = await post('/v1/traces/find', { filter: { userId: `user-${name}` }, anySpan: [{ kind: 'tool_call', hasError: true }, { model: 'fake-model-1' }] });
    check(found.count === 1, `${name}: find ${JSON.stringify(found)}`);
    const t = found.traces[0];
    check(t.traceId === traceId && t.spanCount === 4 && t.errorCount === 1, `${name}: summary ${JSON.stringify(t)}`);
    check(t.inputTokens === 320 && t.outputTokens === 40 && t.sessionId === `conv-${words[name]}`, `${name}: summary ${JSON.stringify(t)}`);
    // Usage: the parts of the counts are not added to them, and the first token is 250 ms after the first model call.
    check(t.cacheReadTokens === 80 && t.reasoningTokens === 10 && t.timeToFirstTokenMs >= 250 && t.timeToFirstTokenMs < 5250, `${name}: usage ${JSON.stringify(t)}`);
    // Cost from --prices, in nano-dollars: input (90 x 2000 + 30 x 500) + (150 x 2000 + 50 x 500), output 40 x 10000.
    check(t.inputCostNanos === 520000 && t.outputCostNanos === 400000 && t.costNanos === 920000, `${name}: cost ${JSON.stringify(t)}`);
    check(byKind.model_generation.every((s) => s.costComputed === true && s.timeToFirstTokenMs === 250 && Math.abs(s.cost - s.inputCost - s.outputCost) < 1e-12), `${name}: model spans, cost and first token`);
    check(spans.filter((s) => s.kind !== 'model_generation').every((s) => !('cost' in s) || s.cost === null), `${name}: only model calls have a cost`);
    console.log(`e2e: ${name}: found trace ${traceId} by "${words[name]}", ${t.spanCount} spans, ${t.inputTokens}+${t.outputTokens} tokens`);
  }

  // A trace's span list, one span, and export as JSON lines (ANU-57, ANU-59): through TLS, with the key.
  const auth = { authorization: `Bearer ${writer.key}` };
  const getJson = async (path) => {
    const r = await fetch(api + path, { headers: auth });
    return { status: r.status, json: await r.json() };
  };
  const page1 = (await getJson(`/v1/traces/${sent.proto}/spans?limit=3`)).json;
  check(page1.count === 4 && page1.spans.length === 3 && typeof page1.nextCursor === 'string', `span list page 1: ${JSON.stringify(page1)}`);
  const page2 = (await getJson(`/v1/traces/${sent.proto}/spans?limit=3&cursor=${page1.nextCursor}`)).json;
  check(page2.count === 4 && page2.spans.length === 1 && page2.nextCursor === null, `span list page 2: ${JSON.stringify(page2)}`);
  const rows = [...page1.spans, ...page2.spans];
  const root = rows.find((r) => r.parentSpanId === null);
  check(root?.kind === 'agent_run' && rows.filter((r) => r.parentSpanId === root.spanId).length === 3, `span list: the tree ${JSON.stringify(rows)}`);
  check(rows.every((r) => !('input' in r) && !('attributes' in r)) && rows.filter((r) => r.hasError).length === 1, `span list: rows ${JSON.stringify(rows)}`);
  const failed = rows.find((r) => r.hasError);
  const one = await getJson(`/v1/traces/${sent.proto}/spans/${failed.spanId}`);
  check(one.status === 200 && one.json.spanId === failed.spanId && one.json.error === 'orders API timed out' && typeof one.json.input === 'string', `one span: ${JSON.stringify(one)}`);
  check((await getJson(`/v1/traces/${sent.proto}/spans/0000000000000000`)).status === 404, 'a span that is not there');
  const exported = await fetch(`${api}/v1/export`, { method: 'POST', headers: { ...auth, 'content-type': 'application/json' }, body: '{}' });
  const lines = (await exported.text()).split('\n');
  check(exported.status === 200 && exported.headers.get('content-type') === 'application/x-ndjson', `export: ${exported.status} ${exported.headers.get('content-type')}`);
  check(exported.headers.get('transfer-encoding') === 'chunked', `export: transfer-encoding ${exported.headers.get('transfer-encoding')}`);
  check(lines.pop() === '' && lines.length === 12, `export: ${lines.length} lines, want the 12 spans of the 3 runs`);
  const spansOut = lines.map((l) => JSON.parse(l));
  check(spansOut.every((s, i) => i === 0 || spansOut[i - 1].startedAt <= s.startedAt), 'export: oldest first');
  check(Object.values(sent).every((id) => spansOut.filter((s) => s.traceId === id).length === 4), 'export: 4 spans of each run');
  const some = await fetch(`${api}/v1/export`, { method: 'POST', headers: auth, body: JSON.stringify({ filter: { traceId: sent.grpc, kind: 'model_generation' } }) });
  check((await some.text()).split('\n').filter(Boolean).length === 2, 'export of a filter: the 2 model calls of one run');
  const noScores = await fetch(`${api}/v1/export/scores`, { method: 'POST', headers: auth, body: '{}' });
  check(noScores.status === 200 && (await noScores.text()) === '', 'export of scores: none yet');
  check((await fetch(`${api}/v1/export`, { method: 'POST', body: '{}' })).status === 401, 'export without a key');
  console.log(`e2e: span list (4 rows in 2 pages), one span, export (${lines.length} lines, chunked) through TLS with the key`);

  // Keys: none or a wrong one is a 401. A key added to the file while the server runs works within seconds
  // (the file is read every 2 s); it reads only its own tenant and, read-only, cannot write.
  const none = await call('/v1/count', {}, null);
  check(none.status === 401 && none.json.error.includes('API key'), `no key: ${JSON.stringify(none)}`);
  check((await call('/v1/count', {}, keygen('e2e', 'read').key)).status === 401, 'a key that is not in the file');
  const reader = keygen('other', 'read');
  appendFileSync(keysFile, reader.line);
  let r;
  for (let i = 0; i < 100 && (r = await call('/v1/count', {}, reader.key)).status === 401; i++) await new Promise((res) => setTimeout(res, 100));
  check(r.status === 404, `the new key of tenant "other" (no data): ${JSON.stringify(r)}`);
  const header = await fetch(`${api}/v1/count`, { method: 'POST', body: '{}', headers: { authorization: `Bearer ${reader.key}`, 'x-magpie-tenant': 'e2e' } });
  check(header.status === 403, `a header that names another tenant: ${header.status}`);
  r = await call('/v1/scores', { scores: [{ traceId: sent.proto, name: 'x', value: 1 }] }, reader.key);
  check(r.status === 403, `a read-only key writes: ${JSON.stringify(r)}`);
  console.log('e2e: keys: 401 without a key or with an unknown one; a new key works after a reload; 403 for another tenant and for a write');
  // A text cut inside an emoji (user review F1): an app keeps the first 31 characters of an answer, and the cut falls
  // inside the emoji. The JSON exporter sends the half of the surrogate pair as an escape (\ud83d); before, the
  // server refused the whole batch (400), and OTLP clients do not send a 400 again: 21 of 21 spans were lost. Each
  // exporter sends 20 spans and the cut one; all 21 must be stored, and the cut text the same from all three.
  const cut = 'Your parcel is on its way now \u{1F600} thanks'.slice(0, 31);
  check(cut.charCodeAt(30) === 0xd83d, 'the cut is inside the emoji');
  for (const [name, make] of Object.entries(exporters)) {
    const provider = new TracerProvider({ resource: resourceFromAttributes({ 'service.name': `e2e-cut-${name}` }), spanProcessors: [new BatchSpanProcessor({ exporter: make() })] });
    const tracer = provider.getTracer('magpie-e2e-cut', '1.0.0');
    for (let i = 0; i < 21; i++) {
      const s = tracer.startSpan('chat fake-model', { attributes: { 'gen_ai.operation.name': 'chat', 'gen_ai.completion': `cutbatch${name} ${i === 20 ? cut : i}` } });
      s.end();
    }
    // An exporter that the server refused rejects its flush: the count below says what was lost.
    await provider.forceFlush().catch((e) => console.error(`e2e: ${name}: the export of the batch with a cut emoji failed: ${[e].flat().map((x) => `${x?.message} ${x?.data ?? ''}`).join('; ')}`));
    await provider.shutdown().catch(() => {});
  }
  const cutTexts = [];
  for (const name of Object.keys(exporters)) {
    let count = 0;
    for (let i = 0; i < 100 && count < 21; i++) {
      count = (await post('/v1/count', { filter: { text: { words: `cutbatch${name}` } } })).count;
      if (count < 21) await new Promise((r) => setTimeout(r, 100));
    }
    check(count === 21, `${name}: ${count} of the 21 spans of the batch with a cut emoji were stored`);
    const [hit] = (await post('/v1/search', { filter: { text: { words: `cutbatch${name} parcel` } } })).spans;
    check(hit, `${name}: the span with the cut text was not found`);
    const one = await (await fetch(`${api}/v1/traces/${hit.traceId}/spans/${hit.spanId}`, { headers: { authorization: `Bearer ${writer.key}` } })).json();
    cutTexts.push(one.output.slice(`cutbatch${name} `.length));
  }
  check(cutTexts.every((t) => t === 'Your parcel is on its way now \ufffd'), `the cut text: ${JSON.stringify(cutTexts)}`);
  console.log('e2e: a batch with a text cut inside an emoji: 21 of 21 spans stored by each exporter (proto, json, grpc), the cut half is U+FFFD in all three');
} finally {
  server.kill('SIGTERM');
  const { code, signal } = await exited;
  rmSync(dir, { recursive: true, force: true });
  if (code !== 0 || !log.includes('tenant stores closed') || log.includes('with errors')) {
    console.error(`e2e: FAIL: server exit code ${code}, signal ${signal}`);
    process.exitCode = 1;
  }
}
if (!process.exitCode) console.log('e2e: ok');
