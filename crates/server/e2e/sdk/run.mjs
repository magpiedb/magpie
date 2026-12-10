// ANU-96: an app that calls the OpenAI or the Anthropic SDK directly (no agent framework) sends its model calls to
// magpie-server with the setup of docs-site/agent-setup.mdx and guides/openai-anthropic.mdx, and each prompt is found
// again by a word of it. No paid key: the SDKs call a fake model server here (OPENAI_BASE_URL, ANTHROPIC_BASE_URL).
//
// The cases, each a plain app with no tracing code:
//   python-openai, python-anthropic: `opentelemetry-instrument python app.py` (zero code; OpenInference instrumentors)
//   js-openai, js-anthropic: `node --import ./instrumentation-<sdk>.mjs app.mjs` (ES modules)
//   js-openai-cjs: the same with `require` (CommonJS)
//
//   cargo build --release -p magpie-server
//   cd crates/server/e2e/sdk && npm ci && uv venv --python 3.13 .venv && uv pip install --python .venv/bin/python -r requirements.txt
//   node run.mjs                          # MAGPIE_SERVER=<path> for another binary; CASES=js-openai,... for some
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const bin = process.env.MAGPIE_SERVER ?? join(here, '../../../../target/release/magpie-server');
const venv = join(here, '.venv/bin');
const dir = mkdtempSync(join(tmpdir(), 'magpie-e2e-sdk-'));

const CASES = [
  { name: 'python-openai', cmd: [join(venv, 'opentelemetry-instrument'), join(venv, 'python'), 'app_openai.py'], model: 'gpt-4o-mini' },
  { name: 'python-anthropic', cmd: [join(venv, 'opentelemetry-instrument'), join(venv, 'python'), 'app_anthropic.py'], model: 'claude-sonnet-4-5' },
  { name: 'js-openai', cmd: ['node', '--import', './instrumentation-openai.mjs', 'app_openai.mjs'], model: 'gpt-4o-mini' },
  { name: 'js-anthropic', cmd: ['node', '--import', './instrumentation-anthropic.mjs', 'app_anthropic.mjs'], model: 'claude-sonnet-4-5' },
  { name: 'js-openai-cjs', cmd: ['node', '--import', './instrumentation-openai.mjs', 'app_openai.cjs'], model: 'gpt-4o-mini' },
].filter((c) => !process.env.CASES || process.env.CASES.split(',').includes(c.name));

let failed = 0;
const fail = (msg) => {
  console.error(`e2e-sdk: FAIL: ${msg}`);
  failed++;
};

// The fake model server: the OpenAI chat completions route and the Anthropic messages route. The answer repeats the
// last word of the prompt, so a check sees that the output of the span is this call's answer.
const ANSWER = (word) => `The fake model answers about ${word}.`;
const lastWord = (text) => String(text).trim().split(/\s+/).at(-1).replace(/[^\w-]/g, '');
const fake = createServer((req, res) => {
  let body = '';
  req.on('data', (c) => (body += c));
  req.on('end', () => {
    const r = JSON.parse(body || '{}');
    const user = (r.messages ?? []).filter((m) => m.role === 'user').at(-1)?.content ?? '';
    const send = (o) => {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify(o));
    };
    if (req.url.endsWith('/chat/completions')) {
      send({
        id: 'chatcmpl-fake', object: 'chat.completion', created: Math.floor(Date.now() / 1000), model: r.model,
        choices: [{ index: 0, message: { role: 'assistant', content: ANSWER(lastWord(user)) }, finish_reason: 'stop' }],
        usage: { prompt_tokens: 21, completion_tokens: 9, total_tokens: 30 },
      });
    } else if (req.url.endsWith('/messages')) {
      send({
        id: 'msg_fake', type: 'message', role: 'assistant', model: r.model, stop_reason: 'end_turn', stop_sequence: null,
        content: [{ type: 'text', text: ANSWER(lastWord(user)) }],
        usage: { input_tokens: 23, output_tokens: 11 },
      });
    } else {
      res.writeHead(404, { 'content-type': 'application/json' });
      res.end('{"error":"not a route of the fake model server"}');
    }
  });
});
await new Promise((ok) => fake.listen(0, '127.0.0.1', ok));
const fakeUrl = `http://127.0.0.1:${fake.address().port}`;

// The server, on ports it chooses (its start line names them).
const server = spawn(bin, ['--dir', join(dir, 'store'), '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0'], { stdio: ['ignore', 'ignore', 'pipe'] });
let log = '';
const base = await new Promise((ok, no) => {
  server.stderr.on('data', (d) => {
    log += d;
    const m = /OTLP\/HTTP and query API on (http:\/\/127\.0\.0\.1:\d+)/.exec(log);
    if (m) ok(m[1]);
  });
  server.on('exit', (code) => no(new Error(`the server ended (${code}): ${log}`)));
});

const post = async (path, body) => (await fetch(base + path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) })).json();

function run(cmd, env) {
  return new Promise((ok) => {
    const p = spawn(cmd[0], cmd.slice(1), { cwd: here, env, stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    let err = '';
    p.stdout.on('data', (d) => (out += d));
    p.stderr.on('data', (d) => (err += d));
    const timer = setTimeout(() => p.kill('SIGKILL'), 60_000); // a helper process ends by itself (lessons.md)
    p.on('close', (code) => {
      clearTimeout(timer);
      ok({ code, out, err });
    });
  });
}

try {
  for (const c of CASES) {
    // A made-up word of this case and this run: found only in this case's spans.
    const word = `zq${c.name.replace(/[^a-z]/g, '')}${process.pid}`;
    const env = {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      // As the docs write them.
      OTEL_EXPORTER_OTLP_ENDPOINT: base,
      OTEL_EXPORTER_OTLP_PROTOCOL: 'http/protobuf',
      OTEL_SERVICE_NAME: c.name,
      OTEL_METRICS_EXPORTER: 'none',
      OTEL_LOGS_EXPORTER: 'none',
      // The SDKs, against the fake model server.
      OPENAI_API_KEY: 'sk-fake-key-for-the-test',
      OPENAI_BASE_URL: `${fakeUrl}/v1`,
      ANTHROPIC_API_KEY: 'sk-ant-fake-key-for-the-test',
      ANTHROPIC_BASE_URL: fakeUrl,
      PROMPT: `Please tell me about ${word}`,
    };
    const r = await run(c.cmd, env);
    if (r.code !== 0 || !r.out.includes(ANSWER(word))) {
      fail(`${c.name}: the app ended with ${r.code}: ${r.out}\n${r.err}`);
      continue;
    }
    // The span is searchable after the next commit (0.5 s): wait up to 15 s.
    let found;
    for (let i = 0; i < 60 && !found?.count; i++) {
      await new Promise((ok) => setTimeout(ok, 250));
      found = await post('/v1/traces/find', { anySpan: [{ text: { words: word } }], limit: 10 });
    }
    if (found?.count !== 1) {
      fail(`${c.name}: ${found?.count ?? 0} traces with the word of the prompt, not 1 (app stderr: ${r.err.slice(0, 2000)})`);
      continue;
    }
    const t = found.traces[0];
    const { spans } = await (await fetch(`${base}/v1/traces/${t.traceId}`)).json();
    const model = spans.filter((s) => s.kind === 'model_generation');
    const m = model.find((s) => s.input.includes(word));
    const facts = spans.map((s) => ({ name: s.name, kind: s.kind, model: s.model, service: s.service, inputTokens: s.inputTokens, outputTokens: s.outputTokens }));
    if (!m) {
      fail(`${c.name}: no model_generation span with the prompt: ${JSON.stringify(facts)}`);
      continue;
    }
    const want = { model: c.model, service: c.name };
    const problems = [];
    if (m.model !== want.model) problems.push(`model ${m.model}`);
    if (m.service !== want.service) problems.push(`service ${m.service}`);
    if (!m.output.includes(ANSWER(word))) problems.push(`output ${JSON.stringify(m.output).slice(0, 300)}`);
    if (!(m.inputTokens > 0 && m.outputTokens > 0)) problems.push(`tokens ${m.inputTokens}/${m.outputTokens}`);
    if (model.length !== 1) problems.push(`${model.length} model spans`);
    if (problems.length) {
      fail(`${c.name}: ${problems.join('; ')}; spans ${JSON.stringify(facts)}`);
      continue;
    }
    console.log(`e2e-sdk: ${c.name}: ok (${spans.length} span${spans.length === 1 ? '' : 's'}: ${spans.map((s) => `${s.kind} "${s.name}"`).join(', ')}; model ${m.model}; tokens ${m.inputTokens}/${m.outputTokens}; input ${JSON.stringify(m.input.slice(0, 80))})`);
  }
} finally {
  server.kill('SIGTERM');
  await new Promise((ok) => server.on('exit', ok));
  fake.close();
  rmSync(dir, { recursive: true, force: true });
}
if (failed) {
  console.error(`e2e-sdk: ${failed} of ${CASES.length} cases failed`);
  process.exit(1);
}
console.log(`e2e-sdk: all ${CASES.length} cases passed`);
