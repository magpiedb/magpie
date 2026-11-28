// Mastra's shared "observability vNext" suite on Magpie. It also covers logs, metrics, scores and feedback,
// which this adapter does not implement: those tests fail (README.md has the counts).
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll } from 'vitest';
import { ObservabilityStorageMagpie } from '../src/index';
import { createObservabilityVNextTests } from './.mastra-suite/observability-vnext/index';

const root = fs.mkdtempSync(path.join(os.tmpdir(), 'magpie-mastra-vnext-'));
afterAll(() => fs.rmSync(root, { recursive: true, force: true }));
let n = 0;
const dirs = new Map<ObservabilityStorageMagpie, string>();

createObservabilityVNextTests({
  capabilities: { label: 'Magpie', preferredStrategy: 'batch-with-updates' },
  // A fresh store per test, as the suite asks.
  getStorage: () => {
    const dir = path.join(root, `s${n++}`);
    const storage = new ObservabilityStorageMagpie({ path: dir, options: { durability: 'none', commitInterval: null } });
    dirs.set(storage, dir);
    return storage;
  },
  cleanup: async storage => {
    const s = storage as ObservabilityStorageMagpie;
    await s.close();
    fs.rmSync(dirs.get(s)!, { recursive: true, force: true });
    dirs.delete(s);
  },
});
