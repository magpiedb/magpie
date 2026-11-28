// Copies Mastra's shared observability storage tests from a Mastra checkout into test/.mastra-suite (not in git),
// so that their imports (@mastra/core, vitest) resolve from this package.
//   MASTRA_SRC=/path/to/mastra node test/copy-suite.mjs      (default /tmp/mastra-src)
import { execFileSync } from 'node:child_process';
import { cpSync, rmSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const src = process.env.MASTRA_SRC ?? '/tmp/mastra-src';
const to = fileURLToPath(new URL('./.mastra-suite/', import.meta.url));
rmSync(to, { recursive: true, force: true });
for (const dir of ['observability', 'observability-vnext']) {
  cpSync(`${src}/stores/_test-utils/src/domains/${dir}`, `${to}${dir}`, {
    recursive: true,
    // Mastra's own unit tests of the fixtures: not adapter tests.
    filter: path => !path.endsWith('.test.ts'),
  });
}
const commit = execFileSync('git', ['-C', src, 'rev-parse', 'HEAD'], { encoding: 'utf8' }).trim();
writeFileSync(`${to}COMMIT`, `${commit}\n`);
console.log(`copied Mastra's observability storage tests from ${src} at ${commit}`);
