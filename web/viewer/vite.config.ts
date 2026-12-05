// The viewer's build: a static single-page app that magpie-server serves at / (D-ui-1). The output goes straight
// into the server crate (crates/server/viewer/, committed), and `node stamp.mjs write` records the hash of the
// sources and of the output there, so `cargo test -p magpie-server` fails when the build is older than its sources.
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { brotliCompressSync, brotliDecompressSync, constants, gunzipSync, gzipSync } from 'node:zlib';
import type { Plugin } from 'vite';
import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

const outDir = '../../crates/server/viewer';

/**
 * A `.br` (Brotli 11) and a `.gz` (gzip 9) copy of every text file of the build, when it is smaller (D-ui-8): the
 * server sends one of them when the request's Accept-Encoding takes it (crates/server/src/ui.rs). Each copy is
 * decoded again here, and the build fails if it is not the file.
 */
function compressed(): Plugin {
  const TEXT = /\.(html|js|css|svg|txt)$/;
  const files = (dir: string): string[] => readdirSync(dir, { withFileTypes: true }).flatMap((e) => (e.isDirectory() ? files(join(dir, e.name)) : [join(dir, e.name)]));
  return {
    name: 'magpie-compressed',
    apply: 'build',
    closeBundle() {
      for (const f of files(resolve(outDir)).filter((f) => TEXT.test(f))) {
        const raw = readFileSync(f);
        const br = brotliCompressSync(raw, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_MODE]: constants.BROTLI_MODE_TEXT, [constants.BROTLI_PARAM_SIZE_HINT]: raw.length } });
        const gz = gzipSync(raw, { level: 9 });
        if (!brotliDecompressSync(br).equals(raw) || !gunzipSync(gz).equals(raw)) throw new Error(`${f}: a compressed copy does not decode to the file`);
        if (br.length < raw.length) writeFileSync(`${f}.br`, br);
        if (gz.length < raw.length) writeFileSync(`${f}.gz`, gz);
      }
    },
  };
}

export default defineConfig({
  plugins: [react(), tailwindcss(), compressed()],
  base: '/',
  build: {
    outDir,
    emptyOutDir: true,
    // Hashed files go to /ui/a/ (the server lets a browser keep them); public/ui/ (icon, font licenses) to /ui/.
    assetsDir: 'ui/a',
    // Never a data: URL: the CSP allows files of this origin only.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    sourcemap: false,
    target: 'es2022',
    reportCompressedSize: false,
    // The first script is about 460 kB (React DOM, TanStack Router and Query, Motion, the trace list; F85): served
    // from the binary, compressed (D-ui-8), kept by the browser.
    chunkSizeWarningLimit: 600,
  },
  server: {
    // `pnpm dev`: the API of a server started on the default port.
    proxy: { '/v1': 'http://127.0.0.1:4318' },
  },
  test: {
    environment: 'jsdom',
    include: ['src/**/*.test.{ts,tsx}'],
    setupFiles: ['src/test/setup.ts'],
  },
});
