// Mastra's shared querySpans conformance tests on Magpie. The adapter has a subset of querySpans (README.md).
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll } from 'vitest';
import { ObservabilityStorageMagpie } from '../src/index';
import { createSpanQueryTests } from './.mastra-suite/observability-vnext/span-query';

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-mastra-sq-'));
const storage = new ObservabilityStorageMagpie({ path: dir, options: { durability: 'none', commitInterval: null } });
afterAll(async () => {
  await storage.close();
  fs.rmSync(dir, { recursive: true, force: true });
});

createSpanQueryTests(() => storage);
