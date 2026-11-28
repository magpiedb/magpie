// End-to-end test: a standard OpenTelemetry SDK sends a fake agent run to magpie-server, and the run is found
// again through the HTTP query API by a word from a prompt. One run per OTLP exporter: protobuf over HTTP,
// JSON over HTTP, gRPC. No real model is called: the spans and their GenAI attributes are made up here.
//
//   cargo build --release -p magpie-server && npm ci && node run.mjs
//   MAGPIE_SERVER=<path to binary> overrides the binary.

import { spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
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

// Port 0: the system picks free ports; the server prints them.
const server = spawn(bin, ['--dir', dir, '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0', '--durability', 'os'], {
  stdio: ['ignore', 'inherit', 'pipe'],
});
let log = '';
const exited = new Promise((resolve) => server.on('exit', (code, signal) => resolve({ code, signal })));
const addrs = await new Promise((resolve, reject) => {
  server.stderr.on('data', (d) => {
    log += d;
    process.stderr.write(d);
    const m = log.match(/on http:\/\/([\d.]+:\d+), OTLP\/gRPC on ([\d.]+:\d+)/);
    if (m) resolve({ http: m[1], grpc: m[2] });
  });
  server.on('exit', () => reject(new Error(`server exited early:\n${log}`)));
  setTimeout(() => reject(new Error('server did not start in 30 s')), 30_000);
});
const api = `http://${addrs.http}`;

async function post(path, body) {
  const r = await fetch(api + path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });
  const json = await r.json();
  check(r.ok, `${path} ${JSON.stringify(body)} -> ${r.status} ${JSON.stringify(json)}`);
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
  grpc: () => new GrpcExporter({ url: `http://${addrs.grpc}`, compression: 'gzip' }),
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

    const { spans } = await (await fetch(`${api}/v1/traces/${traceId}`)).json();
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
    console.log(`e2e: ${name}: found trace ${traceId} by "${words[name]}", ${t.spanCount} spans, ${t.inputTokens}+${t.outputTokens} tokens`);
  }
} finally {
  server.kill('SIGTERM');
  const { code, signal } = await exited;
  rmSync(dir, { recursive: true, force: true });
  if (code !== 0 || !log.includes('store closed')) {
    console.error(`e2e: FAIL: server exit code ${code}, signal ${signal}`);
    process.exitCode = 1;
  }
}
if (!process.exitCode) console.log('e2e: ok');
