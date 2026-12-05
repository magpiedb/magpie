# Release

The steps to publish a version of Magpie, in order, with what to check after each. Only Anurag runs them: nothing in this repo publishes by itself, and no agent publishes. Launch item 14 (`docs/LAUNCH.md`) prepared them; the dry runs of 2026-12-04 are in "What was checked", at the end.

What is published, and where:

| package | registry | from | how |
|---|---|---|---|
| `magpiedb` (Rust crate, `crates/core`) | crates.io | your machine | `cargo publish` |
| `magpiedb` (PyPI, `bindings/python`): 4 wheels and the sdist | PyPI | workflow `python-release`, from the tag only | trusted publishing (no token), only after the approval gate of step 0 |
| `magpiedb-darwin-arm64`, `magpiedb-darwin-x64`, `magpiedb-linux-x64-gnu`, `magpiedb-linux-arm64-gnu`, then `magpiedb` (npm, `bindings/node`) | npm | the tarballs of workflow `node-release`, from your machine | `npm publish <tarball>` |

Not published: `magpie-server` and `magpie-s3` (`publish = false`; users build the server from source or with the `Dockerfile`), `magpiedb-mastra` (private, never published).

A version can never be published twice on any of the three registries. A bad release is yanked (step 8) and fixed with the next patch version.

## 0. One time: accounts

- crates.io: sign in with GitHub, verify your email address (crates.io refuses a publish without it), make an API token with the scopes `publish-new` and `publish-update`, then `cargo login`.
- npm: an account with two-factor auth on, then `npm login`. Check: `npm whoami` prints your name.
- PyPI: an account with two-factor auth on. Do NOT add the publisher yet: see "PyPI: the approval gate" below.

### PyPI: the approval gate (a prerequisite; until it holds, publishing to PyPI stays off)

Publishing to PyPI is ON only when PyPI lists this workflow as a trusted publisher of `magpiedb`. Without that, PyPI refuses every upload of the workflow. So the publisher is the switch, and it is added LAST, after the gate below is in place and checked.

1. The repository is public. On the GitHub Free, Pro and Team plans, "required reviewers are only available for public repositories" (<https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments>, read 2026-12-04). On 2026-12-04 the repository was private and had no environment (`gh api repos/intojhanurag/magpie --jq .visibility` gave `private`; `gh api repos/intojhanurag/magpie/environments` gave `{"total_count":0,"environments":[]}`). The launch makes it public (`docs/LAUNCH.md`, item 16). While it is private: no PyPI publisher, no `publish=true`.
2. GitHub, repository Settings > Environments > New environment `pypi`:
   - Required reviewers: you. "Prevent self-review" OFF: you start the run and you approve it, and with it ON nobody could approve your run.
   - Deployment branches and tags: "Selected branches and tags", ONE rule, of type tag, with the pattern `v*`. No branch rule. (The labels of the GitHub page can differ a little: the check below is the proof.)
   A job that names an environment that does not exist creates it with no protection. So this comes before the first run with `publish=true`.
3. Check, and stop if one line differs:

   ```sh
   gh api repos/intojhanurag/magpie --jq .visibility    # public
   gh api repos/intojhanurag/magpie/environments/pypi --jq '{rules: [.protection_rules[] | {type, prevent_self_review, reviewers: [.reviewers[]?.reviewer.login]}], branch_policy: .deployment_branch_policy}'
   # a rule with reviewers ["intojhanurag"] and prevent_self_review false; branch_policy {"protected_branches":false,"custom_branch_policies":true}. HTTP 404: no environment pypi: stop
   gh api repos/intojhanurag/magpie/environments/pypi/deployment-branch-policies --jq '[.branch_policies[] | {name, type}]'
   # exactly [{"name":"v*","type":"tag"}]
   ```

4. Only now: on PyPI, "Your account" > "Publishing", add a pending publisher: PyPI project `magpiedb`, owner `intojhanurag`, repository `magpie`, workflow `python-release.yml`, environment `pypi`. A pending publisher does not hold the name: publish soon after (the name was free on 2026-12-04).

The workflow has its own check too, whatever the settings: with `publish=true`, the job `release_ref` stops the run before any build unless it is of the tag `refs/tags/v<version>`, `<version>` the one of the package, and the job `publish` checks it again on the files right before the upload (`.github/release-ref.sh`; its cases: `.github/release-ref.sh --self-test`, also in `ci`). A dry run, `publish=false`, may run from any branch.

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
git rev-parse 'v0.1.0^{commit}' origin/main     # the same id twice: the tag is the commit whose ci passed
git push origin v0.1.0
```

## 2. The crate `magpiedb`

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk   # this Mac only (AGENTS.md)
cargo publish --dry-run -p magpiedb     # ends with "warning: aborting upload due to dry run"
cargo publish -p magpiedb
```

The lines "ignoring test ... is not included in the published package" (one for each file of `crates/core/tests/`: 40 on 2026-12-05) are expected: the tests are not in the package (they need `testdata/` of the repo). So is the line "ignoring `package.build` entry `build.rs`": out of the package on purpose, the published crate refuses its test features `pieces-default`, `test-record-blocks` and `test-pieces-by-hand` (D340). Before the publish, `.github/package-check.sh` must end with `package-check: passed` (it builds against the package as a user of crates.io would; CI job `packages_pack` runs it too).

Check:
- <https://crates.io/crates/magpiedb> shows 0.1.0; <https://docs.rs/magpiedb/0.1.0> builds (some minutes).
- In a new folder: `cargo new try-magpiedb && cd try-magpiedb && cargo add magpiedb@0.1.0`, put the example of `crates/core/README.md` in `src/main.rs`, `cargo run`. It prints `1 spans with the phrase, 0 traces with a failed tool call`.

## 3. The Python package `magpiedb`

Only when the approval gate of step 0 is in place and its check passed. Otherwise stop here: the crate and npm do not need it.

```sh
gh workflow run python-release.yml --ref v0.1.0 -f publish=true    # the TAG, never a branch: a branch is refused
gh run list --workflow python-release.yml --limit 1        # the run id
gh run watch <run id>
```

The job `release_ref` checks the tag first. The jobs `wheels` (4) and `sdist` build, check for a test feature (`.github/release-check.sh`), and run the tests on the wheels of macOS arm64 and Linux x64 and on the sdist. Then `publish` waits for your approval (the environment `pypi`). Before you approve:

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

The job `build` makes the 4 binaries and tests those of macOS arm64 and Linux x64. The job `pack` makes the 5 tarballs (`bindings/node/scripts/pack.mjs`), installs them in a new folder and runs `bindings/node/scripts/smoke.mjs`.

The order matters: the main package names the four platform packages, and a user who installs it while one of them is missing gets no binary. So never publish the tarballs by hand: `bindings/node/scripts/publish.mjs` does it. It checks the 5 files first, uploads the four platform packages one after the other and STOPS at the first failed upload, then checks that the registry has all four (`npm view magpiedb-<platform>@0.1.0 version`), and only then uploads `magpiedb`. npm asks for a one-time password at each upload. If it stops, fix the cause and run it again: it skips what is on the registry already. Its tests: `bindings/node/test/publish.test.mjs` (a stub npm, part of `npm test`).

First the dry run, from the root of this repo at the tag (`npm publish --dry-run`: no login, nothing uploaded). Read its output: 5 dry uploads, platform packages first.

```sh
REPO=$PWD
node "$REPO/bindings/node/scripts/publish.mjs" /tmp/magpiedb-npm --dry-run
```

Then the real publish:

```sh
cd /tmp/magpiedb-npm
node "$REPO/bindings/node/scripts/publish.mjs" .
```

It ends with `publish: done: magpiedb@0.1.0 and its four platform packages are on the registry`. Any other end is a stop: read its message. Never run `npm publish` in `bindings/node`: that folder has no binary, and its `prepublishOnly` stops it.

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
| npm | `node --test test/publish.test.mjs`: `scripts/publish.mjs` against a stub npm (no registry) | 8 of 8 pass: a failed upload (the first, or the third) stops the run and the main package is never tried; an upload the registry does not show stops the main package; a missing or wrong tarball or no login uploads nothing; a second run uploads only what is missing; the dry mode adds `--dry-run` to every upload. Before the script existed: 7 of 8 failed |
| npm | the reviewer's stub run of the publish block (fails the first upload; review of `4773274`) | on the old block: 5 uploads, the main package too, exit 0. On the new block: 1 upload, then a stop, exit 1, the main package never tried |
| npm | `scripts/publish.mjs <folder> --dry-run` with the real npm 11.21.1, on test tarballs (a `package.json` only) | 5 `npm publish --dry-run`, the platform packages first, the main package last; nothing uploaded (`npm view magpiedb` still E404) |
| PyPI | `.github/release-ref.sh --self-test` | 15 of 15 cases: a branch, a wrong tag, a tag without `v`, a pre-release version and wrong files are refused; the release tag with its files passes |
| PyPI | a simulation of `python-release` with `publish=true` (the real `release-ref.sh` lines run; every build step taken as passed) | the old workflow reaches the upload from `refs/heads/main` and from `refs/tags/v0.1.1`. The new one stops in `release_ref` for both, and reaches it only from `refs/tags/v0.1.0` |
| PyPI | the gate check of step 0, read only, 2026-12-04 | `private`; `environments/pypi`: HTTP 404; `deployment-branch-policies`: HTTP 404. So: stop, no PyPI publisher yet |
| PyPI | `maturin sdist`, `maturin build --release` (maturin 1.16.0), `twine check --strict` (twine 7.0.0) | both PASSED. sdist `magpiedb-0.1.0.tar.gz`: 458,486 bytes, 50 files (the Python package, its tests and smoke script, `crates/core` without its tests, `LICENSE`, `README.md`, a workspace `Cargo.toml` and `Cargo.lock`; no test store, result file or data set). Wheel `magpiedb-0.1.0-cp39-abi3-macosx_11_0_arm64.whl`: 4,037,040 bytes, 9 files (the module of 9,851,056 bytes without symbols, `__init__.py`, `__init__.pyi`, `py.typed`, `LICENSE`, an SBOM); `.github/release-check.sh`: no test feature |
| PyPI | the wheel in a new venv of Python 3.9.6 | the smoke test (open, write, commit, count, search, find the trace) and the 27 tests of `bindings/python/tests` pass; the error class is `magpiedb.MagpieError` (its module is `magpiedb`; a bad option is caught as it) |
| PyPI | `pip install` of the sdist in a new venv of Python 3.12.13 (builds with Rust) | builds; the smoke test passes |
| PyPI | the classifiers against `trove-classifiers` 2026.9.21.13 | all 9 valid |

Not checked here: the Linux binaries and wheels (they are built only by the workflows), Windows (no build), the upload itself.
