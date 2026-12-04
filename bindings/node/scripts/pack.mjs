// The npm tarballs of a release: one `magpiedb-<platform>` package per prebuilt binary and the main package
// `magpiedb`, which names them as optionalDependencies (npm installs only the one that fits the machine).
//
//   node bindings/node/scripts/pack.mjs <folder with the built files> <out folder>
//
// The folder holds, at any depth, `magpiedb.<platform>.node` for EVERY target of `napi.targets` and `binding.js`
// (all copies of it the same): the artifacts of the workflow `node-release`. The other files come from this
// checkout. Each package is put together in a new temporary folder, so this checkout does not change: the
// LICENSE of the repo root goes into each (npm leaves out a symlink), the binary into its platform package, the
// optionalDependencies into the main package. Then `npm pack` makes `<out>/<name>-<version>.tgz`. It stops with
// exit 1 when a binary is missing, a version differs, a binary has the mark of a test feature
// (.github/release-check.sh), or a tarball holds a file it should not. Nothing is published.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const fail = (msg) => {
  console.error(`pack: ${msg}`)
  process.exit(1)
}
const [built, out] = process.argv.slice(2).map((p) => p && resolve(p))
if (!built || !out) fail('usage: node bindings/node/scripts/pack.mjs <folder with the built files> <out folder>')

const node = resolve(dirname(fileURLToPath(import.meta.url)), '..')
const repo = resolve(node, '../..')
const readJson = (f) => JSON.parse(readFileSync(f, 'utf8'))
const main = readJson(join(node, 'package.json'))
const { binaryName, targets } = main.napi
if (main.private) fail('package.json is private: npm would refuse it')

// Every file under the folder of the built files, by name.
const found = new Map()
const walk = (dir) => {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name)
    if (e.isDirectory()) walk(p)
    else found.set(e.name, [...(found.get(e.name) ?? []), p])
  }
}
walk(built)

// The platform packages: one folder in npm/ per target (made by `napi create-npm-dirs`).
const platforms = readdirSync(join(node, 'npm'), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name).sort()
if (platforms.length !== targets.length) fail(`npm/ has ${platforms.length} folders, napi.targets has ${targets.length}`)
const binaries = []
const plans = platforms.map((p) => {
  const pkg = readJson(join(node, 'npm', p, 'package.json'))
  const file = `${binaryName}.${p}.node`
  if (pkg.name !== `${main.name}-${p}`) fail(`npm/${p}: the name is ${pkg.name}, not ${main.name}-${p}`)
  if (pkg.version !== main.version) fail(`npm/${p}: version ${pkg.version}, package.json has ${main.version}`)
  if (pkg.main !== file) fail(`npm/${p}: main is ${pkg.main}, not ${file}`)
  const copies = found.get(file) ?? []
  if (copies.length !== 1) fail(`${copies.length} copies of ${file} under ${built}: need exactly one`)
  binaries.push(copies[0])
  return { dir: join(node, 'npm', p), pkg, files: ['package.json', 'README.md'], binary: copies[0], file }
})

// binding.js picks the binary of the machine; every build writes the same file.
const bindings = found.get('binding.js') ?? []
if (bindings.length === 0) fail(`no binding.js under ${built}`)
const sameText = new Set(bindings.map((f) => readFileSync(f, 'utf8')))
if (sameText.size !== 1) fail(`the ${bindings.length} copies of binding.js under ${built} differ`)

// No binary built with a test feature of magpiedb.
try {
  execFileSync(join(repo, '.github/release-check.sh'), binaries, { stdio: 'inherit' })
} catch {
  fail('.github/release-check.sh refused a binary (above): nothing was packed')
}

mkdirSync(out, { recursive: true })
const stage = mkdtempSync(join(tmpdir(), 'magpiedb-pack-'))
const packed = []
const pack = (dir, allowed) => {
  const [info] = JSON.parse(execFileSync('npm', ['pack', '--json', '--pack-destination', out], { cwd: dir, encoding: 'utf8' }))
  const names = info.files.map((f) => f.path).sort()
  const extra = names.filter((n) => !allowed.includes(n))
  const missing = allowed.filter((n) => !names.includes(n))
  if (extra.length || missing.length) fail(`${info.filename}: extra files ${JSON.stringify(extra)}, missing ${JSON.stringify(missing)}`)
  packed.push(info)
}
try {
  for (const plan of plans) {
    const dir = join(stage, plan.pkg.name)
    mkdirSync(dir)
    for (const f of plan.files) copyFileSync(join(plan.dir, f), join(dir, f))
    copyFileSync(join(repo, 'LICENSE'), join(dir, 'LICENSE'))
    copyFileSync(plan.binary, join(dir, plan.file))
    pack(dir, ['LICENSE', 'README.md', plan.file, 'package.json'].sort())
  }
  const dir = join(stage, main.name)
  mkdirSync(dir)
  for (const f of ['index.js', 'index.d.ts', 'README.md']) copyFileSync(join(node, f), join(dir, f))
  copyFileSync(bindings[0], join(dir, 'binding.js'))
  copyFileSync(join(repo, 'LICENSE'), join(dir, 'LICENSE'))
  const pkg = { ...main, optionalDependencies: Object.fromEntries(plans.map((p) => [p.pkg.name, main.version])) }
  writeFileSync(join(dir, 'package.json'), JSON.stringify(pkg, null, 2) + '\n')
  pack(dir, ['LICENSE', 'README.md', 'binding.js', 'index.d.ts', 'index.js', 'package.json'])
} finally {
  rmSync(stage, { recursive: true, force: true })
}

for (const info of packed) {
  const file = join(out, info.filename)
  const sha256 = createHash('sha256').update(readFileSync(file)).digest('hex')
  console.log(`${info.filename}\t${statSync(file).size} bytes\t${info.files.length} files\tsha256 ${sha256}`)
}
