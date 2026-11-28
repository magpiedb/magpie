// Mastra's shared observability storage tests (the ones `createTestSuite` runs for every Mastra store), on Magpie.
// npm run test:mastra   (copies them from a Mastra checkout first; see README.md)
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll } from 'vitest';
import { MagpieStore } from '../src/index';
import { createObservabilityTests } from './.mastra-suite/observability/index';

const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-mastra-obs-'));
const storage = new MagpieStore({ path: dir, options: { durability: 'none', commitInterval: null } });
afterAll(async () => {
  await storage.close();
  fs.rmSync(dir, { recursive: true, force: true });
});

createObservabilityTests({ storage });
