// The viewer's build: a static single-page app that magpie-server serves at / (D-ui-1). The output goes straight
// into the server crate (crates/server/viewer/, committed), and `node stamp.mjs write` records the hash of the
// sources and of the output there, so `cargo test -p magpie-server` fails when the build is older than its sources.
import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

export default defineConfig({
  plugins: [react(), tailwindcss()],
  base: '/',
  build: {
    outDir: '../../crates/server/viewer',
    emptyOutDir: true,
    // Hashed files go to /ui/a/ (the server lets a browser keep them); public/ui/ (icon, font licenses) to /ui/.
    assetsDir: 'ui/a',
    // Never a data: URL: the CSP allows files of this origin only.
    assetsInlineLimit: 0,
    modulePreload: { polyfill: false },
    sourcemap: false,
    target: 'es2022',
    reportCompressedSize: false,
    // One script of about 540 kB (React, TanStack Router and Query, Motion): served from the binary, kept by the browser.
    chunkSizeWarningLimit: 800,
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
