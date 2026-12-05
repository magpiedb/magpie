// The stamp of the built viewer (D-ui-2): `crates/server/viewer.stamp` holds the SHA-256 of the viewer's sources
// (this folder) and of the built files (crates/server/viewer/). `cargo test -p magpie-server` computes both again
// (tests/ui.rs, `the_built_viewer_is_the_build_of_its_sources`) and fails when they differ: a source changed and
// the build was not made again, or a built file was edited by hand. The Rust test has the same rules: change both.
//
//   node stamp.mjs write    after `vite build` (`pnpm build` runs it)
//   node stamp.mjs check    exit 1 when the stamp is old
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const built = join(here, '../../crates/server/viewer');
const stampFile = join(here, '../../crates/server/viewer.stamp');

/** Folders of the sources that are not inputs of the build. */
const SKIP_DIRS = new Set(['node_modules', 'test', 'e2e', 'coverage']);

/** The files of `dir` (relative paths with `/`), sorted by their bytes. Names that start with a dot are left out. */
function files(dir, sources, rel = '') {
  const out = [];
  for (const e of readdirSync(join(dir, rel), { withFileTypes: true })) {
    if (e.name.startsWith('.')) continue;
    const path = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) {
      if (!(sources && SKIP_DIRS.has(e.name))) out.push(...files(dir, sources, path));
    } else if (!(sources && (e.name.includes('.test.') || e.name.endsWith('.md')))) {
      out.push(path);
    }
  }
  return out.sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)));
}

/** SHA-256 over every file: its path, a zero byte, its length in decimal, a zero byte, its bytes. */
export function treeHash(dir, sources) {
  const h = createHash('sha256');
  for (const f of files(dir, sources)) {
    const bytes = readFileSync(join(dir, f));
    h.update(`${f}\0${bytes.length}\0`);
    h.update(bytes);
  }
  return h.digest('hex');
}

const stamp = () => `sources ${treeHash(here, true)}\nbuild ${treeHash(built, false)}\n`;

const mode = process.argv[2];
if (mode === 'write') {
  writeFileSync(stampFile, stamp());
  console.log(`stamp: ${stampFile}`);
} else if (mode === 'check') {
  const want = stamp();
  const have = readFileSync(stampFile, 'utf8');
  if (have !== want) {
    console.error(`stamp: the built viewer is not the build of these sources.\nhave:\n${have}want:\n${want}Run: pnpm --dir web/viewer build`);
    process.exit(1);
  }
  console.log('stamp: the build matches its sources');
} else {
  console.error('usage: node stamp.mjs write|check');
  process.exit(2);
}
