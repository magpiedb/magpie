// Publishes the five npm tarballs of a release (made by scripts/pack.mjs in the workflow `node-release`) in the only
// safe order, and stops at the first thing that is wrong. The job `publish` of that workflow runs it, with trusted
// publishing: npm checks the identity of the workflow, no login and no token (docs/RELEASE.md, step 4).
//
//   node bindings/node/scripts/publish.mjs <folder with the 5 tarballs> --dry-run   # npm publish --dry-run: uploads nothing
//   node bindings/node/scripts/publish.mjs <folder with the 5 tarballs>             # the real publish
//
// 1. Before any upload: the five files `<name>-<platform>-<version>.tgz` and `<name>-<version>.tgz` are there (the
//    names and version of this checkout's package.json and npm/), each holds the name and version it should, the
//    main one names the four platform packages at this version, and (a real run by hand) `npm whoami` works.
// 2. The four platform packages, one after the other. A platform version that is already on the registry is skipped
//    (a second run after a stop). The first failed upload stops the run: nothing after it is tried.
// 3. A real run checks that the registry has all four (`npm view <name>-<platform>@<version> version`, for up to 10 minutes
//    for the registry to catch up). One missing: stop, the main package is not uploaded.
// 4. Then the main package, then the same check of it.
// npm asks for the one-time password of each upload itself. A dry run uses `npm publish --dry-run` (no login, no
// upload) and does not stop at step 3, where nothing can be on the registry yet: it shows what is there.
import { execFileSync, spawnSync } from 'node:child_process'
import { existsSync, readFileSync, readdirSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const args = process.argv.slice(2)
const dry = args.includes('--dry-run')
const [dist] = args.filter((a) => a !== '--dry-run').map((a) => resolve(a))
const say = (msg) => console.log(`publish: ${msg}`)
const fail = (msg) => {
  console.error(`publish: ${msg}`)
  process.exit(1)
}
if (!dist || args.filter((a) => a !== '--dry-run').length !== 1) fail('usage: node bindings/node/scripts/publish.mjs <folder with the 5 tarballs> [--dry-run]')

const node = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const main = JSON.parse(readFileSync(join(node, 'package.json'), 'utf8'))
const version = main.version
const platforms = readdirSync(join(node, 'npm'), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => `${main.name}-${e.name}`).sort()
if (platforms.length !== main.napi.targets.length) fail(`npm/ has ${platforms.length} folders, napi.targets has ${main.napi.targets.length}`)
const tarball = (name) => join(dist, `${name}-${version}.tgz`)

// 1. The files, before anything is uploaded.
for (const name of [...platforms, main.name]) {
  const file = tarball(name)
  if (!existsSync(file)) fail(`no ${file}: nothing was published`)
  let pkg
  try {
    pkg = JSON.parse(execFileSync('tar', ['-xzOf', file, 'package/package.json'], { encoding: 'utf8' }))
  } catch {
    fail(`${file} has no package/package.json: nothing was published`)
  }
  if (pkg.name !== name || pkg.version !== version) fail(`${file} holds ${pkg.name}@${pkg.version}, not ${name}@${version}: nothing was published`)
  if (name === main.name) {
    const want = Object.fromEntries(platforms.map((p) => [p, version]).sort())
    const got = Object.fromEntries(Object.entries(pkg.optionalDependencies ?? {}).sort())
    if (JSON.stringify(got) !== JSON.stringify(want)) fail(`${file}: optionalDependencies are ${JSON.stringify(got)}, not ${JSON.stringify(want)}: nothing was published`)
  }
}
// A GitHub job with `id-token: write` has no login: `npm publish` gets a short token for each package by itself.
const trusted = Boolean(process.env.ACTIONS_ID_TOKEN_REQUEST_URL)
if (!dry && !trusted && spawnSync('npm', ['whoami'], { stdio: ['ignore', 'pipe', 'inherit'] }).status !== 0) fail('`npm whoami` failed: run `npm login` first. Nothing was published')

// `npm view <name>@<version> version` prints the version when the registry has it.
const onRegistry = (name) => {
  const r = spawnSync('npm', ['view', `${name}@${version}`, 'version'], { encoding: 'utf8' })
  return r.status === 0 && r.stdout.trim() === version
}
const waitMs = Number(process.env.MAGPIEDB_PUBLISH_WAIT_MS ?? 10000)
// 10 minutes: npm works on a new file for "a few minutes" before it shows it (0.2.1: more than 1, less than 10).
const onRegistrySoon = (name) => {
  for (let i = 0; i < 60; i++) {
    if (onRegistry(name)) return true
    if (waitMs > 0) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, waitMs)
  }
  return false
}

const uploaded = []
const upload = (name) => {
  if (!dry && onRegistry(name)) {
    say(`${name}@${version} is on the registry already: skipped`)
    return
  }
  say(`${dry ? 'dry run of' : 'uploading'} ${name}@${version}`)
  const r = spawnSync('npm', ['publish', tarball(name), '--access', 'public', ...(dry ? ['--dry-run'] : [])], { stdio: 'inherit' })
  if (r.status !== 0) {
    const left = [...platforms, main.name].filter((n) => n !== name && !uploaded.includes(n))
    fail(`npm publish of ${name}@${version} failed (exit ${r.status}). STOPPED: nothing after it was tried. ${dry ? 'Dry run' : `Uploaded in this run: ${uploaded.join(', ') || 'none'}`}. Not tried: ${left.join(', ') || 'none'}. ${main.name}@${version} was NOT published. Fix the cause and run this script again: it skips what is on the registry.`)
  }
  uploaded.push(name)
}

// 2. The platform packages.
for (const p of platforms) upload(p)

// 3. All four on the registry, before the main package.
if (dry) {
  for (const p of platforms) say(`dry run: ${p}@${version} is ${onRegistry(p) ? '' : 'NOT '}on the registry now (a real run uploads the main package only when all four are)`)
} else {
  const missing = platforms.filter((p) => !onRegistrySoon(p))
  if (missing.length) fail(`the registry does not show ${missing.map((p) => `${p}@${version}`).join(', ')}. STOPPED: ${main.name}@${version} was NOT published. Check with \`npm view <name>@${version} version\` and run this script again.`)
  say(`the registry has all four platform packages at ${version}`)
}

// 4. The main package.
upload(main.name)
if (dry) say('dry run done: nothing was uploaded')
else if (!onRegistrySoon(main.name)) fail(`${main.name}@${version} was uploaded, but the registry does not show it yet: check \`npm view ${main.name}@${version} version\``)
else say(`done: ${main.name}@${version} and its four platform packages are on the registry`)
