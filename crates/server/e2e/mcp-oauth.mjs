// End-to-end test of the MCP browser login (ANU-116, crates/server/src/oauth.rs) with the official MCP TypeScript
// client (`@modelcontextprotocol/client`: its Streamable HTTP transport and its OAuth provider, as an agent uses
// them) and a real Chromium on the consent page (Playwright). The real binary with --auth keys and two tenants:
//
//   1. the client calls /mcp with no token: 401, and the SDK finds the login by itself (the metadata of the 401,
//      registration, the authorization URL with PKCE, `resource` and `state`);
//   2. Chromium opens that URL, types a read key of tenant acme, sees "Let ... read acme?",
//      clicks Allow; the browser lands on the client's loopback redirect URI with the code;
//   3. the SDK trades the code (`finishAuth`), connects again and calls the tools: it reads acme's trace, and never
//      globex's;
//   4. a refresh by the SDK (its access token made unknown: the 401 makes it use its refresh token), then the login
//      taken back by the admin command: the SDK's refresh is refused and it must log in again;
//   5. a login code of `magpie-server mcp login-code` instead of a key, for tenant globex.
//
// The server's --public-url must be the address the client uses, and the server picks its own port: the test runs a
// small proxy on a port of its own (kept, so no other process can take it) that passes every request on with its
// Host header, as a reverse proxy in front of Magpie does.
//
//   cargo build --release -p magpie-server && (cd crates/server/e2e && npm ci && npx playwright install chromium && node mcp-oauth.mjs)
// MAGPIE_SERVER=<binary> overrides the binary.

import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { createServer, request } from 'node:http';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { Client, StreamableHTTPClientTransport, UnauthorizedError } from '@modelcontextprotocol/client';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '../../..');
const bin = process.env.MAGPIE_SERVER ?? join(repo, 'target/release/magpie-server');
const dir = mkdtempSync(join(tmpdir(), 'magpie-mcp-oauth-e2e-'));
const closers = [];
/** Every request through the proxy (method and path, no query): printed when the test fails. */
const seen = [];
let serverLog = '';
let failed = false;

function fail(msg) {
  failed = true;
  throw new Error(`mcp-oauth e2e: FAIL: ${msg}`);
}
function check(cond, msg) {
  if (!cond) fail(msg);
}
const say = (m) => console.error(`mcp-oauth e2e: ${m}`);

/** A plain HTTP server on 127.0.0.1, port 0: resolves with its port. */
function listen(handler) {
  const s = createServer(handler);
  closers.push(() => new Promise((r) => s.close(r)));
  return new Promise((resolve) => s.listen(0, '127.0.0.1', () => resolve(s.address().port)));
}

/** The admin command `magpie-server mcp ...`: stdout. */
function admin(...args) {
  const r = spawnSync(bin, ['mcp', ...args, '--keys-file', join(dir, 'conf/keys.jsonl')], { encoding: 'utf8' });
  check(r.status === 0, `mcp ${args.join(' ')}: ${r.stderr}`);
  return r.stdout.trim();
}

function keygen(tenant, rights) {
  const r = spawnSync(bin, ['keygen', '--tenant', tenant, '--rights', rights], { encoding: 'utf8' });
  check(r.status === 0, `keygen: ${r.stderr}`);
  return { line: r.stdout.trim(), key: r.stderr.trim().split('\n').pop().trim() };
}

/** An OAuth provider of the SDK that keeps everything in memory, as an agent keeps it in its own store. */
class Provider {
  constructor(redirectUrl) {
    this.redirect = redirectUrl;
    this.client = undefined;
    this.saved = undefined;
    this.verifier = undefined;
    this.authorizationUrl = undefined;
    this.discovery = undefined;
  }
  get redirectUrl() {
    return this.redirect;
  }
  get clientMetadata() {
    return { client_name: 'Magpie e2e agent', redirect_uris: [this.redirect], grant_types: ['authorization_code', 'refresh_token'], response_types: ['code'], token_endpoint_auth_method: 'none' };
  }
  state() {
    return 'e2e-state-1';
  }
  clientInformation() {
    return this.client;
  }
  saveClientInformation(info) {
    this.client = info;
  }
  tokens() {
    return this.saved;
  }
  saveTokens(tokens) {
    this.saved = tokens;
  }
  redirectToAuthorization(url) {
    this.authorizationUrl = new URL(url);
  }
  saveCodeVerifier(v) {
    this.verifier = v;
  }
  codeVerifier() {
    return this.verifier;
  }
  saveDiscoveryState(state) {
    this.discovery = state;
  }
  discoveryState() {
    return this.discovery;
  }
  // The server said the stored credentials are no longer good (a login taken back): forget them, as an agent does.
  invalidateCredentials(scope) {
    if (scope === 'all' || scope === 'tokens') this.saved = undefined;
    if (scope === 'all' || scope === 'client') this.client = undefined;
    if (scope === 'all' || scope === 'verifier') this.verifier = undefined;
    if (scope === 'all' || scope === 'discovery') this.discovery = undefined;
  }
}

/** Connects the SDK client; an UnauthorizedError (the login is needed) is returned, not thrown. */
async function connect(base, provider) {
  const transport = new StreamableHTTPClientTransport(new URL(`${base}/mcp`), { authProvider: provider });
  const client = new Client({ name: 'magpie-e2e', version: '1.0.0' });
  try {
    await client.connect(transport);
    return { client, transport };
  } catch (e) {
    if (e instanceof UnauthorizedError) return { transport, unauthorized: true };
    throw e;
  }
}

/** The browser step: opens the authorization URL, gives `credential`, allows; resolves with the code and state. */
async function approve(page, url, credential, tenant, callback) {
  const landed = callback.next();
  await page.goto(url.href);
  check((await page.title()).includes('Magpie'), `the page title: ${await page.title()}`);
  check((await page.content()).includes('Magpie e2e agent'), 'the page names the app');
  await page.getByLabel('Your API key').fill(credential);
  await page.getByRole('button', { name: 'Continue' }).click();
  const heading = page.getByRole('heading', { name: /^Let .* read / });
  await heading.waitFor();
  // "Allow" comes where "Continue" was: the second click of a double-click must not press it (D537).
  const allow = await page.getByRole('button', { name: 'Allow' }).boundingBox();
  await page.mouse.click(allow.x + allow.width / 2, allow.y + allow.height / 2);
  await page.waitForTimeout(200);
  check(await heading.isVisible(), 'a click on Allow as soon as the question shows allowed the login');
  const question = await heading.textContent();
  check(question === `Let Magpie e2e agent read ${tenant}?`, `the question names the tenant: ${question}`);
  await page.getByRole('button', { name: 'Allow' }).click();
  return landed;
}

/** search_spans through the SDK: the number of spans found. */
async function found(client, words) {
  const r = await client.callTool({ name: 'search_spans', arguments: { filter: { text: { words } } } });
  check(!r.isError, `search_spans ${words}: ${JSON.stringify(r.content)}`);
  return JSON.parse(r.content[0].text).spans.length;
}

let browser;
let server;
try {
  // Keys: acme read (the person), acme write (the app that sends traces), globex write.
  mkdirSync(join(dir, 'conf'));
  const acme = keygen('acme', 'read');
  const acmeWrite = keygen('acme', 'write');
  const globexWrite = keygen('globex', 'write');
  writeFileSync(join(dir, 'conf/keys.jsonl'), [acme.line, acmeWrite.line, globexWrite.line].join('\n') + '\n');

  // The proxy's port first: it is the public URL. Then the server, then the proxy passes requests on to it.
  let upstream;
  const proxyPort = await listen((req, res) => {
    seen.push(`${req.method} ${req.url.split('?')[0]}`);
    const out = request({ host: '127.0.0.1', port: upstream, method: req.method, path: req.url, headers: req.headers }, (r) => {
      res.writeHead(r.statusCode, r.headers);
      r.pipe(res);
    });
    out.on('error', (e) => {
      res.writeHead(502);
      res.end(String(e));
    });
    req.pipe(out);
  });
  const base = `http://127.0.0.1:${proxyPort}`;
  server = spawn(bin, ['--tenants-dir', join(dir, 'tenants'), '--auth', 'keys', '--keys-file', join(dir, 'conf/keys.jsonl'), '--public-url', base, '--durability', 'none', '--no-ui', '--http-addr', '127.0.0.1:0', '--grpc-addr', '127.0.0.1:0'], { stdio: ['ignore', 'ignore', 'pipe'] });
  let log = '';
  upstream = await new Promise((resolve, reject) => {
    server.stderr.on('data', (d) => {
      log += d;
      serverLog += d;
      const m = log.match(/OTLP\/HTTP and query API on http:\/\/[\d.]+:(\d+)/);
      if (m) resolve(Number(m[1]));
    });
    server.on('exit', (code) => reject(new Error(`server ended (${code}):\n${log}`)));
    setTimeout(() => reject(new Error(`no start line in 60 s:\n${log}`)), 60_000);
  });
  say(`server up behind ${base}`);

  // One trace per tenant, over OTLP/JSON.
  const send = async (key, id, text) => {
    const now = BigInt(Date.now()) * 1_000_000n;
    const span = { traceId: id.padEnd(32, '0'), spanId: '1111111111111111', name: 'invoke_agent', kind: 1, startTimeUnixNano: String(now), endTimeUnixNano: String(now + 1_000_000n), attributes: [{ key: 'gen_ai.operation.name', value: { stringValue: 'invoke_agent' } }, { key: 'input.value', value: { stringValue: text } }] };
    const r = await fetch(`${base}/v1/traces`, { method: 'POST', headers: { 'content-type': 'application/json', authorization: `Bearer ${key}` }, body: JSON.stringify({ resourceSpans: [{ scopeSpans: [{ spans: [span] }] }] }) });
    check(r.ok, `OTLP: ${r.status} ${await r.text()}`);
  };
  await send(acmeWrite.key, 'acac', 'acme refund for order seven');
  await send(globexWrite.key, 'b0b0', 'globex quarterly plan');

  // The client's loopback redirect URI: a server of the test, which takes the code as an agent does.
  const waiting = [];
  const callbackPort = await listen((req, res) => {
    const u = new URL(req.url, 'http://127.0.0.1');
    res.writeHead(200, { 'content-type': 'text/plain' });
    res.end('You can close this page.');
    waiting.shift()?.({ params: u.searchParams, code: u.searchParams.get('code'), state: u.searchParams.get('state'), iss: u.searchParams.get('iss'), error: u.searchParams.get('error') });
  });
  const callback = { next: () => new Promise((resolve) => waiting.push(resolve)) };
  const redirect = `http://127.0.0.1:${callbackPort}/callback`;

  browser = await chromium.launch();
  const page = await browser.newPage();
  // Wait for the commit of the spans (0.5 s after the write).
  await new Promise((r) => setTimeout(r, 1500));

  // 1-3: the whole login with a key.
  const p = new Provider(redirect);
  let c = await connect(base, p);
  check(c.unauthorized, 'the first connect needs the login');
  check(p.client?.client_id?.startsWith('mgpc_'), `registered: ${JSON.stringify(p.client)}`);
  const url = p.authorizationUrl;
  check(url && url.origin === base && url.pathname === '/oauth/authorize', `the authorization URL: ${url}`);
  check(url.searchParams.get('code_challenge_method') === 'S256' && url.searchParams.get('code_challenge'), 'PKCE S256');
  check(url.searchParams.get('resource') === `${base}/mcp`, `resource: ${url.searchParams.get('resource')}`);
  check(url.searchParams.get('state') === 'e2e-state-1', 'state');
  const back = await approve(page, url, acme.key, 'acme', callback);
  check(back.code?.startsWith('mgpa_') && back.state === 'e2e-state-1' && back.iss === base, `the redirect: ${JSON.stringify(back)}`);
  check(!page.url().includes(acme.key), 'the key is never in a URL');
  // The SDK checks `iss` against the issuer it found (RFC 9207) before it redeems the code.
  await c.transport.finishAuth(back.params);
  check(p.saved?.access_token?.startsWith('mgpo_') && p.saved?.refresh_token?.startsWith('mgpr_'), 'tokens saved');
  c = await connect(base, p);
  check(!c.unauthorized, 'connected with the token');
  const tools = await c.client.listTools();
  check(tools.tools.some((t) => t.name === 'search_spans'), 'tools/list');
  check((await found(c.client, 'refund')) === 1, 'acme reads its trace');
  check((await found(c.client, 'globex')) === 0, 'acme never reads globex');
  await c.client.close();
  say('login with a key: PASS');

  // 4: a refresh by the SDK, then the login taken back.
  const firstRefresh = p.saved.refresh_token;
  p.saved = { ...p.saved, access_token: 'mgpo_00' };
  c = await connect(base, p);
  check(!c.unauthorized, 'the SDK refreshed by itself');
  check(p.saved.refresh_token !== firstRefresh && p.saved.access_token !== 'mgpo_00', 'a new refresh token (rotation)');
  check((await found(c.client, 'refund')) === 1, 'reads after the refresh');
  await c.client.close();
  const logins = admin('logins');
  check(logins.split('\n').length === 2 && logins.includes('Magpie e2e agent') && logins.includes('\tacme\t'), `mcp logins:\n${logins}`);
  const id = logins.split('\n')[1].split('\t')[0];
  check(admin('revoke', id).startsWith('1 MCP login(s) taken back'), 'mcp revoke');
  await new Promise((r) => setTimeout(r, 3000)); // the server reads the file every 2 s
  c = await connect(base, p);
  check(c.unauthorized, 'after the revocation the SDK must log in again');
  say('refresh and revocation: PASS');

  // 5: a login code for globex, in a new agent.
  const code = admin('login-code', '--tenant', 'globex');
  check(/^[0-9A-Z]{4}-[0-9A-Z]{4}-[0-9A-Z]{4}$/.test(code), `a login code: ${code.length} characters`);
  await new Promise((r) => setTimeout(r, 2500));
  const g = new Provider(redirect);
  c = await connect(base, g);
  check(c.unauthorized, 'a new agent needs the login');
  const gb = await approve(page, g.authorizationUrl, code.toLowerCase(), 'globex', callback);
  await c.transport.finishAuth(gb.params);
  c = await connect(base, g);
  check((await found(c.client, 'globex')) === 1 && (await found(c.client, 'refund')) === 0, 'the code gives globex only');
  await c.client.close();
  say('login with a login code: PASS');

  check(!log.includes(acme.key) && !log.includes(p.saved?.refresh_token ?? 'none') && !log.includes(code), 'no key, token or code in the server log');
  console.log('mcp-oauth e2e: all checks passed');
} catch (e) {
  failed = true;
  console.error(e.stack || String(e));
  console.error(`requests:\n${seen.join('\n')}\nserver log:\n${serverLog}`);
} finally {
  await browser?.close();
  server?.kill();
  for (const close of closers) await close();
  rmSync(dir, { recursive: true, force: true });
  process.exit(failed ? 1 : 0);
}
