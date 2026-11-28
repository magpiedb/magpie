import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    // Mastra's copied suite has its own *.test.ts files; run only ours.
    include: ['test/*.test.ts'],
    // One process per file: each opens its own native Magpie store.
    pool: 'forks',
    testTimeout: 60_000,
    hookTimeout: 60_000,
  },
});
