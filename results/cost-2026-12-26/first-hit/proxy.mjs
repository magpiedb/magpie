// A proxy in front of the server, on a port of its own (printed): node proxy.mjs <server port> <ms round trip> [slow] [h2=<key>,<cert>]
// slow: the TCP slow start of a new or idle connection for the bytes to the browser (first window 14,600 bytes).
// h2: HTTP/2 over TLS to the browser, HTTP/1.1 to the server, as nginx or Caddy.
import net from 'node:net';
import http from 'node:http';
import http2 from 'node:http2';
import { readFileSync } from 'node:fs';

const [to, rtt, ...more] = process.argv.slice(2);
const d = rtt / 2;
const slow = more.includes('slow');
const listen = (s) => new Promise((ok) => s.listen(0, '127.0.0.1', () => ok(s.address().port)));

async function h2(files) {
  const [key, cert] = files.split(',').map((f) => readFileSync(f));
  const agent = new http.Agent({ keepAlive: true });
  const hop = ['connection', 'transfer-encoding', 'keep-alive'];
  return listen(
    http2.createSecureServer({ key, cert }, (q, s) => {
      const headers = Object.fromEntries(Object.entries(q.headers).filter(([k]) => k[0] !== ':'));
      headers.host = `127.0.0.1:${to}`;
      const u = http.request({ port: +to, host: '127.0.0.1', method: q.method, path: q.url, headers, agent }, (r) => {
        s.writeHead(r.statusCode, Object.fromEntries(Object.entries(r.headers).filter(([k]) => !hop.includes(k))));
        r.pipe(s);
      });
      u.on('error', () => s.stream?.destroy());
      q.pipe(u);
    }),
  );
}

const files = more.find((a) => a.startsWith('h2='))?.slice(3);
const next = files ? await h2(files) : +to;
const port = await listen(
  net.createServer((a) => {
    const b = net.connect(next, '127.0.0.1');
    a.setNoDelay(true);
    b.setNoDelay(true);
    a.on('data', (x) => setTimeout(() => b.writable && b.write(x), d));
    const q = [];
    let window = 14600;
    let flying = 0;
    let last = 0;
    const go = () => {
      if (!flying && Date.now() - last > 200 + 2 * d) window = 14600;
      while (q.length && (!slow || flying < window)) {
        const n = slow ? Math.min(q[0].length, window - flying) : q[0].length;
        const part = q[0].subarray(0, n);
        if (n === q[0].length) q.shift();
        else q[0] = q[0].subarray(n);
        flying += n;
        last = Date.now();
        setTimeout(() => a.writable && a.write(part), d);
        setTimeout(() => {
          flying -= n;
          window += n;
          last = Date.now();
          go();
        }, 2 * d);
      }
    };
    b.on('data', (x) => {
      q.push(x);
      go();
    });
    const end = () => setTimeout(() => (a.destroy(), b.destroy()), 4 * d);
    for (const s of [a, b]) s.on('end', end).on('error', end);
  }),
);
console.log(port);
