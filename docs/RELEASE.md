# Release

The steps to publish a version of Magpie, in order, with what to check after each. Only Anurag runs them: nothing in this repo publishes by itself, and no agent publishes. Launch item 14 (`docs/LAUNCH.md`) prepared them; the dry runs of 2026-12-04 are in "What was checked", at the end.

What is published, and where:

| package | registry | from | how |
|---|---|---|---|
| `magpiedb` (Rust crate, `crates/core`) | crates.io | your machine | `cargo publish` |
| `magpiedb` (PyPI, `bindings/python`): 4 wheels and the sdist | PyPI | workflow `python-release` | trusted publishing (no token) |
| `magpiedb-darwin-arm64`, `magpiedb-darwin-x64`, `magpiedb-linux-x64-gnu`, `magpiedb-linux-arm64-gnu`, then `magpiedb` (npm, `bindings/node`) | npm | the tarballs of workflow `node-release`, from your machine | `npm publish <tarball>` |

Not published: `magpie-server` and `magpie-s3` (`publish = false`; users build the server from source or with the `Dockerfile`), `magpiedb-mastra` (private, never published).

A version can never be published twice on any of the three registries. A bad release is yanked (step 8) and fixed with the next patch version.

## 0. One time: accounts

- crates.io: sign in with GitHub, verify your email address (crates.io refuses a publish without it), make an API token with the scopes `publish-new` and `publish-update`, then `cargo login`.
- npm: an account with two-factor auth on, then `npm login`. Check: `npm whoami` prints your name.
- PyPI: an account with two-factor auth on. Under "Your account" > "Publishing", add a pending publisher: PyPI project `magpiedb`, owner `intojhanurag`, repository `magpie`, workflow `python-release.yml`, environment `pypi`. A pending publisher does not hold the name: publish soon after (the name was free on 2026-12-04).
- GitHub: repository settings > Environments > New environment `pypi`, with yourself as a required reviewer. Then the publish job of `python-release` waits for your click, after the wheels are built and tested.

## 1. Before the tag

```sh
git switch main && git pull --ff-only
gh run list --branch main --limit 5                 # the last run of `ci` on this commit: success
cargo test --release -p magpiedb --test fixtures    # the release fixtures fit this build (D255)
```

- Version: one line for every package. For 0.1.0 nothing changes. For a later version: `version` in `[workspace.package]` of the root `Cargo.toml` (the crate, the server and the Python package take it from there), `version` in `bindings/node/package.json`, then `(cd bindings/node && npx napi version)` (the four `npm/*/package.json`), then `cargo check --workspace` (`Cargo.lock`). Check: `grep -rn '"version"' bindings/node/package.json bindings/node/npm/*/package.json` shows one number.
- `CHANGELOG.md`: the date, and what merged since it was written.
- Release fixtures (D255): `testdata/stores/` must hold `v<SCHEMA_VERSION>-*` (`SCHEMA_VERSION` in `crates/core/src/span.rs`). If the format changed since, make them again first, by a decision in `docs/PLAN.md` (command in `crates/core/tests/fixtures.rs`). After release 1 they never change.
- Commit, merge to `main`, wait for `ci` to pass. Then the tag:

```sh
git tag -a v0.1.0 -m "Magpie 0.1.0"
git push origin v0.1.0
```

## 2. The crate `magpiedb`

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk   # this Mac only (AGENTS.md)
cargo publish --dry-run -p magpiedb     # ends with "warning: aborting upload due to dry run"
cargo publish -p magpiedb
```

The 27 lines "ignoring test ... is not included in the published package" are expected: the tests are not in the package (they need `testdata/` of the repo).

Check:
- <https://crates.io/crates/magpiedb> shows 0.1.0; <https://docs.rs/magpiedb/0.1.0> builds (some minutes).
- In a new folder: `cargo new try-magpiedb && cd try-magpiedb && cargo add magpiedb@0.1.0`, put the example of `crates/core/README.md` in `src/main.rs`, `cargo run`. It prints `1 spans with the phrase, 0 traces with a failed tool call`.

## 3. The Python package `magpiedb`

```sh
gh workflow run python-release.yml --ref v0.1.0 -f publish=true
gh run list --workflow python-release.yml --limit 1        # the run id
gh run watch <run id>
```

The jobs `wheels` (4) and `sdist` build, check for a test feature (`.github/release-check.sh`), and run the tests on the wheels of macOS arm64 and Linux x64 and on the sdist. Then `publish` waits for you (the environment `pypi`). Before you approve:

```sh
gh run download <run id> -D /tmp/magpiedb-py
ls /tmp/magpiedb-py/*/            # 4 wheels magpiedb-0.1.0-cp39-abi3-<platform>.whl and magpiedb-0.1.0.tar.gz
```

Check that the Linux wheels say `manylinux` in their names. Then approve the job `publish` on the run page.

Check after:
- <https://pypi.org/project/magpiedb/0.1.0/> lists 5 files.
- In a new venv: `python3 -m venv /tmp/try-py && /tmp/try-py/bin/pip install magpiedb==0.1.0 && /tmp/try-py/bin/python -I bindings/python/scripts/smoke.py` (from the repo root) prints `smoke: ok`.

## 4. The npm packages

```sh
gh workflow run node-release.yml --ref v0.1.0
gh run list --workflow node-release.yml --limit 1          # the run id
gh run watch <run id>
gh run download <run id> -n magpiedb-npm -D /tmp/magpiedb-npm
ls /tmp/magpiedb-npm              # 5 tarballs
```

The job `build` makes the 4 binaries and tests those of macOS arm64 and Linux x64. The job `pack` makes the 5 tarballs (`bindings/node/scripts/pack.mjs`), installs them in a new folder and runs `bindings/node/scripts/smoke.mjs`. Publish the four platform packages first, the main package last: the main package names the four, and a user who installs it before they exist gets no binary.

```sh
cd /tmp/magpiedb-npm
for p in darwin-arm64 darwin-x64 linux-x64-gnu linux-arm64-gnu; do
  npm publish "magpiedb-$p-0.1.0.tgz" --access public --otp <code>    # a new code from your app for each
done
npm publish magpiedb-0.1.0.tgz --access public --otp <code>
```

Never run `npm publish` in `bindings/node`: that folder has no binary, and its `prepublishOnly` stops it.

Check after:
- `npm view magpiedb optionalDependencies` lists the four at 0.1.0.
- In a new folder: `mkdir /tmp/try-npm && cd /tmp/try-npm && npm init -y && npm install magpiedb@0.1.0 && node <repo>/bindings/node/scripts/smoke.mjs` prints `smoke: ok`.

## 5. GitHub release

```sh
gh release create v0.1.0 --title "Magpie 0.1.0" --notes "See CHANGELOG.md"
```

## 6. Update the docs

The root `README.md` still says "Nothing is published yet" and builds the packages from the repo: change it to `npm install magpiedb`, `pip install magpiedb` and `cargo add magpiedb`. Change `docs/PRODUCT.md`, `docs/LAUNCH.md` (item 16) and the Linear project.

## 7. After the first release (for 0.2.0)

- npm: trusted publishing needs packages that exist. On npmjs.com, for each of the 5 packages: Settings > Trusted Publisher > GitHub Actions, repository `intojhanurag/magpie`, workflow `node-release.yml`. It needs npm 11.5.1 or newer and Node 22.14 or newer in the workflow, `permissions: id-token: write`, and a public repository for provenance. Then a publish job can go into `node-release.yml`, as in `python-release.yml`.
- crates.io also has trusted publishing; `cargo publish` from your machine works without it.

## 8. A bad release

- crates.io: `cargo yank --version 0.1.0 magpiedb` (new projects cannot pick it; old lock files still can).
- PyPI: the project page > Manage > the release > Options > Yank.
- npm: `npm deprecate magpiedb@0.1.0 "<reason>"` (and the four platform packages). `npm unpublish` works only in the first 72 hours, and the version number can never be used again.
- Then fix, and release 0.1.1 from step 1.

## What was checked (2026-12-04, macOS arm64, branch of launch item 14)

On the branch rebased onto `main` at `bd153b3`, after a restart: the crate dry run, the Python files and their tests, the npm tarballs (byte-equal to those of the first run: same sha256) with the arm64 install, the server suite. From the first run (`32b8f74`, the same package files): the core suite, `npm test`, the x64 install under Rosetta.

Nothing was published, no tag was pushed, no workflow was run on GitHub. The two release workflows have never run there (`gh run list --workflow node-release.yml` and `--workflow python-release.yml` are empty): run each once before the release day (`node-release` never publishes; `python-release` with `publish=false` does not).

| package | check | result |
|---|---|---|
| names | `npm view`, the PyPI and crates.io APIs | `magpiedb` free on npm, PyPI and crates.io; the 4 `magpiedb-<platform>` names free on npm |
| crate `magpiedb` | `cargo publish --dry-run -p magpiedb` | passes: "Packaged 34 files, 1.2MiB (356.6KiB compressed)" (`.crate` 365,206 bytes at `1c69cf8`; the size moves by a few bytes per commit: the package holds the commit id): `src/` (28 files), `LICENSE`, `README.md`, and what cargo adds (`Cargo.toml`, `Cargo.toml.orig`, `Cargo.lock`, `.cargo_vcs_info.json`); no test, test store, result file or data set. The verify build of the unpacked package passes; "aborting upload due to dry run". The core suite on the branch: 365 passed, 0 failed, 23 ignored |
| crate `magpiedb` | the example of `crates/core/README.md` in a new project on the unpacked `.crate` (dependencies resolved fresh from crates.io) | prints `1 spans with the phrase, 0 traces with a failed tool call` |
| server | `cargo test --release -p magpie-server -- --test-threads=2` (for the new `Cargo.lock`) | 113 passed, 0 failed, 14 ignored; the S3 tests say SKIPPED (no MinIO binary on this Mac) |
| npm | `npm test` on the release build (`napi build --release --strip`, aarch64-apple-darwin) | 281 of 281 pass |
| npm | `scripts/pack.mjs` with the real macOS arm64 and x64 binaries (cross-built here) and stand-in files for the 2 Linux ones | 5 tarballs. `magpiedb`: 33,742 bytes, 6 files (`LICENSE`, `README.md`, `binding.js`, `index.d.ts`, `index.js`, `package.json` with the 4 platform packages at 0.1.0 as optionalDependencies). `magpiedb-darwin-arm64`: 4,110,156 bytes; `magpiedb-darwin-x64`: 4,388,549 bytes; 4 files each (`LICENSE`, `README.md`, `package.json`, the binary of 10,198,416 and 10,928,472 bytes) |
| npm | install the main tarball and the platform tarball in a new folder, `scripts/smoke.mjs` | ok with arm64 (Node 24.11.0, npm 11.21.1); ok with x64 (the official Node 24.11.0 x64 under Rosetta, sha256 checked); the main tarball alone fails to load (no binary), as it must |
| npm | `pack.mjs` with a binary missing / with the mark of a test feature | exit 1, nothing packed |
| npm | `npm publish --dry-run` in `bindings/node` | stopped by `prepublishOnly` |
| PyPI | `maturin sdist`, `maturin build --release` (maturin 1.16.0), `twine check --strict` (twine 7.0.0) | both PASSED. sdist `magpiedb-0.1.0.tar.gz`: 458,486 bytes, 50 files (the Python package, its tests and smoke script, `crates/core` without its tests, `LICENSE`, `README.md`, a workspace `Cargo.toml` and `Cargo.lock`; no test store, result file or data set). Wheel `magpiedb-0.1.0-cp39-abi3-macosx_11_0_arm64.whl`: 4,037,040 bytes, 9 files (the module of 9,851,056 bytes without symbols, `__init__.py`, `__init__.pyi`, `py.typed`, `LICENSE`, an SBOM); `.github/release-check.sh`: no test feature |
| PyPI | the wheel in a new venv of Python 3.9.6 | the smoke test (open, write, commit, count, search, find the trace) and the 27 tests of `bindings/python/tests` pass; the error class is `magpiedb.MagpieError` (its module is `magpiedb`; a bad option is caught as it) |
| PyPI | `pip install` of the sdist in a new venv of Python 3.12.13 (builds with Rust) | builds; the smoke test passes |
| PyPI | the classifiers against `trove-classifiers` 2026.9.21.13 | all 9 valid |

Not checked here: the Linux binaries and wheels (they are built only by the workflows), Windows (no build), the upload itself.
