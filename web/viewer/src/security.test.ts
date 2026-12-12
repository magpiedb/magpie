// The rules of the viewer's code (D-ui-6), read from the sources: no way to put a string into the page as HTML or
// code, no request to another origin, no route that writes. The CSP of the server (crates/server/src/ui.rs) blocks
// the same things in the browser; this keeps them out of the code too.

import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';

const root = join(__dirname);
function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = join(dir, e.name);
    if (e.isDirectory()) return e.name === 'test' ? [] : sources(p);
    return /\.(ts|tsx)$/.test(e.name) && !e.name.includes('.test.') ? [p] : [];
  });
}
const files = sources(root).map((p) => ({ p, text: readFileSync(p, 'utf8') }));

const FORBIDDEN: [RegExp, string][] = [
  [/dangerouslySetInnerHTML/, 'React HTML'],
  [/\.(inner|outer)HTML\b/, 'an HTML sink of the DOM'],
  [/insertAdjacentHTML|createContextualFragment|DOMParser|document\.write/, 'an HTML parser'],
  [/\beval\s*\(|new\s+Function\s*\(|setTimeout\s*\(\s*['"`]|setInterval\s*\(\s*['"`]/, 'code from a string'],
  [/setAttribute\s*\(\s*['"`](on|style|href|src)/i, 'an attribute that runs code or loads a URL'],
  [/javascript:/i, 'a javascript: URL'],
  [/https?:\/\/(?!127\.0\.0\.1)/, 'a URL of another origin'],
  [/\bmethod:\s*['"](PUT|DELETE|PATCH)/, 'a method that writes'],
  [/['"`]\/v1\/(scores['"`]|traces\/delete|purge|traces['"`])/, 'a route that writes'],
];

describe('the sources of the viewer', () => {
  it('are found', () => {
    expect(files.length).toBeGreaterThan(10);
    expect(files.some((f) => f.p.endsWith('TracesPage.tsx'))).toBe(true);
  });
  for (const [re, what] of FORBIDDEN) {
    it(`have no ${what}`, () => {
      const bad = files.filter((f) => re.test(f.text)).map((f) => f.p.slice(root.length + 1));
      expect(bad).toEqual([]);
    });
  }
  it('call only the query routes of the API', () => {
    const used = new Set(files.flatMap((f) => [...f.text.matchAll(/['"`](\/v1\/[a-z/]+)/g)].map((m) => m[1])));
    const allowed = ['/v1/storage', '/v1/traces/find', '/v1/traces/stats', '/v1/traces/why', '/v1/traces/diff', '/v1/aggregate', '/v1/search', '/v1/traces/', '/v1/sessions/find', '/v1/sessions/', '/v1'];
    expect([...used].filter((u) => !allowed.includes(u))).toEqual([]);
  });
});
