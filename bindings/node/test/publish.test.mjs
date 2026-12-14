// scripts/publish.mjs against a stub `npm` (never the real one, never a registry): a failed upload stops the run,
// and the main package goes up only after the registry has all four platform packages (docs/RELEASE.md, step 4).
import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const node = join(dirname(fileURLToPath(import.meta.url)), '..')
const script = join(node, 'scripts', 'publish.mjs')
const main = JSON.parse(readFileSync(join(node, 'package.json'), 'utf8'))
const version = main.version
const platforms = readdirSync(join(node, 'npm'), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => `${main.name}-${e.name}`).sort()

// The stub: logs every call, and keeps a fake registry in a file (one `name@version` per line).
//   STUB_FAIL      a publish whose tarball name has this text fails (exit 1) and adds nothing
//   STUB_HIDE      `npm view` of this name says E404 even after a publish
//   STUB_LATE      `npm view` of this name says E404 the first 30 times (npm works on a new file for some minutes)
//   STUB_NO_LOGIN  `npm whoami` fails
const STUB = `#!/bin/sh
printf '%s\\n' "$*" >> "$STUB_LOG"
case "$1" in
  whoami) [ -n "$STUB_NO_LOGIN" ] && { echo "ENEEDAUTH" >&2; exit 1; }; echo stub-user ;;
  view)
    [ -n "$STUB_HIDE" ] && case "$2" in "$STUB_HIDE"@*) echo "npm error 404" >&2; exit 1 ;; esac
    [ -n "$STUB_LATE" ] && case "$2" in "$STUB_LATE"@*) [ "$(grep -c "^view $2 " "$STUB_LOG")" -le 30 ] && { echo "npm error 404" >&2; exit 1; } ;; esac
    if grep -qx "$2" "$STUB_REGISTRY" 2>/dev/null; then echo "\${2##*@}"; else echo "npm error 404" >&2; exit 1; fi ;;
  publish)
    [ -n "$STUB_FAIL" ] && case "$2" in *"$STUB_FAIL"*) echo "npm error publish failed" >&2; exit 1 ;; esac
    case "$*" in *--dry-run*) exit 0 ;; esac
    f=$(basename "$2" .tgz); echo "\${f%-*}@\${f##*-}" >> "$STUB_REGISTRY" ;;
  *) echo "stub: unexpected npm $*" >&2; exit 3 ;;
esac
`

// A folder with the five tarballs as pack.mjs names them; each holds only package/package.json.
function setup({ skip = [], wrongVersion } = {}) {
  const root = mkdtempSync(join(tmpdir(), 'magpiedb-publish-test-'))
  const bin = join(root, 'bin')
  const dist = join(root, 'dist')
  mkdirSync(bin)
  mkdirSync(dist)
  writeFileSync(join(bin, 'npm'), STUB)
  chmodSync(join(bin, 'npm'), 0o755)
  const tarball = (name, pkg) => {
    const dir = join(root, 'src', name, 'package')
    mkdirSync(dir, { recursive: true })
    writeFileSync(join(dir, 'package.json'), JSON.stringify(pkg))
    const file = name === main.name ? `${name}-${version}.tgz` : `${name}-${version}.tgz`
    execFileSync('tar', ['-czf', join(dist, file), '-C', dirname(dir), 'package'])
  }
  for (const p of platforms) if (!skip.includes(p)) tarball(p, { name: p, version: p === wrongVersion ? '9.9.9' : version })
  if (!skip.includes(main.name)) tarball(main.name, { name: main.name, version, optionalDependencies: Object.fromEntries(platforms.map((p) => [p, version])) })
  return { root, bin, dist, log: join(root, 'npm.log'), registry: join(root, 'registry.txt') }
}

function run(t, args, env = {}) {
  const r = spawnSync(process.execPath, [script, t.dist, ...args], {
    encoding: 'utf8',
    env: { PATH: `${t.bin}:${dirname(process.execPath)}:/usr/bin:/bin`, STUB_LOG: t.log, STUB_REGISTRY: t.registry, MAGPIEDB_PUBLISH_WAIT_MS: '0', ...env },
  })
  const calls = existsSync(t.log) ? readFileSync(t.log, 'utf8').trim().split('\n').filter(Boolean) : []
  return { status: r.status, out: r.stdout + r.stderr, calls, publishes: calls.filter((c) => c.startsWith('publish ')) }
}

const done = (t) => rmSync(t.root, { recursive: true, force: true })
const file = (name) => `${name}-${version}.tgz`

test('publish: the first platform upload fails, so nothing else is uploaded', () => {
  const t = setup()
  try {
    const first = platforms[0]
    const r = run(t, [], { STUB_FAIL: file(first) })
    assert.equal(r.status, 1, r.out)
    assert.deepEqual(r.publishes.map((c) => c.split(' ')[1].split('/').pop()), [file(first)], r.out)
    assert.ok(!r.publishes.some((c) => c.includes(`/${file(main.name)}`)), 'the main package must not be uploaded')
  } finally { done(t) }
})

test('publish: a later platform upload fails, so the main package is not uploaded', () => {
  const t = setup()
  try {
    const r = run(t, [], { STUB_FAIL: file(platforms[2]) })
    assert.equal(r.status, 1, r.out)
    assert.equal(r.publishes.length, 3, r.out)
    assert.ok(!r.publishes.some((c) => c.includes(`/${file(main.name)}`)), r.out)
  } finally { done(t) }
})

test('publish: an upload that npm accepts but the registry does not show stops the main package', () => {
  const t = setup()
  try {
    const r = run(t, [], { STUB_HIDE: platforms[1] })
    assert.equal(r.status, 1, r.out)
    assert.equal(r.publishes.length, 4, r.out)
    assert.ok(!r.publishes.some((c) => c.includes(`/${file(main.name)}`)), r.out)
    assert.match(r.out, new RegExp(`${platforms[1]}@${version}`))
  } finally { done(t) }
})

test('publish: a package that npm shows only after some minutes does not stop the release', () => {
  const t = setup()
  try {
    const r = run(t, [], { STUB_LATE: platforms[0] })
    assert.equal(r.status, 0, r.out)
    assert.equal(r.publishes.length, 5, r.out)
  } finally { done(t) }
})

test('publish: all four on the registry, then the main package, in that order', () => {
  const t = setup()
  try {
    const r = run(t, [])
    assert.equal(r.status, 0, r.out)
    assert.deepEqual(r.publishes.map((c) => c.split(' ')[1].split('/').pop()), [...platforms.map(file), file(main.name)])
    for (const c of r.publishes) assert.match(c, /--access public/)
    const lastPlatform = r.calls.findLastIndex((c) => c.startsWith('publish ') && !c.includes(`/${file(main.name)}`))
    const mainAt = r.calls.findIndex((c) => c.includes(`/${file(main.name)}`))
    for (const p of platforms) {
      const view = r.calls.findIndex((c, i) => i > lastPlatform && c === `view ${p}@${version} version`)
      assert.ok(view > lastPlatform && view < mainAt, `the registry check of ${p} must come after the uploads and before the main package\n${r.calls.join('\n')}`)
    }
  } finally { done(t) }
})

test('publish: a second run after a stop uploads only what is missing', () => {
  const t = setup()
  try {
    assert.equal(run(t, [], { STUB_FAIL: file(platforms[2]) }).status, 1)
    writeFileSync(t.log, '')
    const r = run(t, [])
    assert.equal(r.status, 0, r.out)
    assert.deepEqual(r.publishes.map((c) => c.split(' ')[1].split('/').pop()), [...platforms.slice(2).map(file), file(main.name)], r.out)
  } finally { done(t) }
})

test('publish: a missing tarball, a wrong version or no login uploads nothing', () => {
  for (const [what, opts, env] of [
    ['missing main tarball', { skip: [main.name] }, {}],
    ['missing platform tarball', { skip: [platforms[3]] }, {}],
    ['wrong version inside a tarball', { wrongVersion: platforms[1] }, {}],
    ['not logged in', {}, { STUB_NO_LOGIN: '1' }],
  ]) {
    const t = setup(opts)
    try {
      const r = run(t, [], env)
      assert.equal(r.status, 1, `${what}: ${r.out}`)
      assert.equal(r.publishes.length, 0, `${what}: ${r.calls.join('\n')}`)
    } finally { done(t) }
  }
})

test('publish: in a GitHub job with trusted publishing no login is needed', () => {
  const t = setup()
  try {
    const r = run(t, [], { STUB_NO_LOGIN: '1', ACTIONS_ID_TOKEN_REQUEST_URL: 'https://stub.invalid' })
    assert.equal(r.status, 0, r.out)
    assert.equal(r.publishes.length, 5, r.out)
  } finally { done(t) }
})

test('publish --dry-run: every npm publish has --dry-run, and the registry does not change', () => {
  const t = setup()
  try {
    const r = run(t, ['--dry-run'])
    assert.equal(r.status, 0, r.out)
    assert.equal(r.publishes.length, 5, r.out)
    for (const c of r.publishes) assert.match(c, /--dry-run/)
    assert.ok(!existsSync(t.registry) || readFileSync(t.registry, 'utf8').trim() === '', 'a dry run must not add to the registry')
    assert.ok(!r.calls.includes('whoami'), 'a dry run needs no login')
  } finally { done(t) }
})

test('publish --dry-run: a failed dry upload stops the run too', () => {
  const t = setup()
  try {
    const r = run(t, ['--dry-run'], { STUB_FAIL: file(platforms[0]) })
    assert.equal(r.status, 1, r.out)
    assert.equal(r.publishes.length, 1, r.out)
  } finally { done(t) }
})
