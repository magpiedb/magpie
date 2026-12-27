# Release

The steps to publish a version of Magpie, in order, with what to check after each. Nothing in this repo publishes by itself. A publish starts only on Anurag's words "go, publish"; with them, an agent may run these steps (0.1.0, 2026-12-06). The approvals that need his two-factor code stay his. The dry runs of 2026-12-04 are in "What was checked", at the end.

## The short way (since 0.2.1)

After step 1 (the version and the changelog are on `main`, and `ci` is green), and only after Anurag says "publish":

```sh
scripts/release.sh 0.2.1 --check    # looks only
scripts/release.sh 0.2.1            # the tag, the four workflows, the approvals, the public GitHub release
```

It approves PyPI, npm and crates.io only when every build of all four workflows has passed. After a stop it can run again: it skips what is out. Then do the checks of steps 2 to 6 ("Check") and step 7 (the docs). Steps 2 to 6 also say what each workflow does and how to publish by hand when one does not work.

What is published, and where:

| package | registry | from | how |
|---|---|---|---|
| `magpiedb-tantivy` (Rust crate, `crates/tantivy`: our copy of Tantivy, MIT), then `magpiedb` (Rust crate, `crates/core`) | crates.io | workflow `crate-release`, from the tag only | trusted publishing (no token), after the approval of the environment `crates-io` |
| `magpiedb` (PyPI, `bindings/python`): 4 wheels and the sdist | PyPI | workflow `python-release`, from the tag only | trusted publishing (no token), only after the approval gate of step 0 |
| `magpiedb-darwin-arm64`, `magpiedb-darwin-x64`, `magpiedb-linux-x64-gnu`, `magpiedb-linux-arm64-gnu`, then `magpiedb` (npm, `bindings/node`) | npm | workflow `node-release`, from the tag only | trusted publishing (no token), after the approval of the environment `npm` |
| `magpie-server`: 4 archives `magpie-server-<version>-<platform>.tar.gz` (`macos-arm64`, `macos-x64`, `linux-x64`, `linux-arm64`) and `SHA256SUMS` | GitHub Releases | workflow `server-release`, from the tag only | uploaded to the draft release of the tag; public when you publish the draft |
| `magpie-server` image, amd64 and arm64, tags `<version>` and `latest` | GitHub Container Registry, `ghcr.io/magpiedb/magpie-server` | workflow `server-release`, from the tag only | `docker push` with the workflow's own token |

Not on crates.io: `magpie-server` and `magpie-s3` (`publish = false`): the server is published as the downloads and the image above (step 6).

A version can never be published twice on any of the three registries. GitHub Releases and the image registry would let you replace a file or move a tag: do not, after the release is public. A bad release is yanked (step 8) and fixed with the next patch version.

## 0. One time: accounts

npm and crates.io trust the workflows of this repository since 0.2.1, so a release needs no login:

| registry | set up for | workflow | environment |
|---|---|---|---|
| npm, `npm trust github <package> --repo magpiedb/magpie --file node-release.yml --env npm --allow-publish` | each of the 5 packages | `node-release.yml` | `npm` |
| crates.io, the crate > Settings > Trusted Publishing > Add | both crates | `crate-release.yml` | `crates-io` |

The two environments have the same gate as `pypi` (below): an approval, and tags `v*` only. A new npm package must exist before it can trust a workflow, and npm drops the setup when nothing is published within 2 days.

For a publish by hand you need the accounts:

- crates.io: sign in with GitHub, verify your email address (crates.io refuses a publish without it), make an API token with the scopes `publish-new` and `publish-update`, then `cargo login`.
- npm: an account with two-factor auth on, then `npm login`. Check: `npm whoami` prints your name.
- PyPI: an account with two-factor auth on. Do NOT add the publisher yet: see "PyPI: the approval gate" below.

### PyPI: the approval gate (a prerequisite; until it holds, publishing to PyPI stays off)

Publishing to PyPI is ON only when PyPI lists this workflow as a trusted publisher of `magpiedb`. Without that, PyPI refuses every upload of the workflow. So the publisher is the switch, and it is added LAST, after the gate below is in place and checked.

1. The repository is public. On the GitHub Free, Pro and Team plans, "required reviewers are only available for public repositories" (<https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments>, read 2026-12-04). On 2026-12-04 the repository was private and had no environment (`gh api repos/magpiedb/magpie --jq .visibility` gave `private`; `gh api repos/magpiedb/magpie/environments` gave `{"total_count":0,"environments":[]}`). The launch makes it public. While it is private: no PyPI publisher, no `publish=true`.
2. GitHub, repository Settings > Environments > New environment `pypi`:
   - Required reviewers: you. "Prevent self-review" OFF: you start the run and you approve it, and with it ON nobody could approve your run.
   - Deployment branches and tags: "Selected branches and tags", ONE rule, of type tag, with the pattern `v*`. No branch rule. (The labels of the GitHub page can differ a little: the check below is the proof.)
   A job that names an environment that does not exist creates it with no protection. So this comes before the first run with `publish=true`.
3. Check, and stop if one line differs:

   ```sh
   gh api repos/magpiedb/magpie --jq .visibility    # public
   gh api repos/magpiedb/magpie/environments/pypi --jq '{rules: [.protection_rules[] | {type, prevent_self_review, reviewers: [.reviewers[]?.reviewer.login]}], branch_policy: .deployment_branch_policy}'
   # a rule with reviewers ["intojhanurag"] and prevent_self_review false; branch_policy {"protected_branches":false,"custom_branch_policies":true}. HTTP 404: no environment pypi: stop
   gh api repos/magpiedb/magpie/environments/pypi/deployment-branch-policies --jq '[.branch_policies[] | {name, type}]'
   # exactly [{"name":"v*","type":"tag"}]
   ```

4. Only now: on PyPI, "Your account" > "Publishing", add a pending publisher: PyPI project `magpiedb`, owner `magpiedb`, repository `magpie`, workflow `python-release.yml`, environment `pypi`. A pending publisher does not hold the name: publish soon after (the name was free on 2026-12-04).

The workflow has its own check too, whatever the settings: with `publish=true`, the job `release_ref` stops the run before any build unless it is of the tag `refs/tags/v<version>`, `<version>` the one of the package, and the job `publish` checks it again on the files right before the upload (`.github/release-ref.sh`; its cases: `.github/release-ref.sh --self-test`, also in `ci`). A dry run, `publish=false`, may run from any branch.

## 1. Before the tag

```sh
git switch main && git pull --ff-only
gh run list --branch main --limit 5                 # the last run of `ci` on this commit: success
cargo test --release -p magpiedb --test fixtures --test release_0_1_0   # the release fixtures fit this build (D255), and a store of the published 0.1.0 gives its answers (D567)
```

- Version: one line for every package. For 0.1.0 nothing changes. For a later version: `version` in `[workspace.package]` of the root `Cargo.toml` (the crate, the server and the Python package take it from there), `version` in `bindings/node/package.json`, then `(cd bindings/node && npx napi version)` (the four `npm/*/package.json`), then `info.version` in `crates/server/openapi.json` (`cargo test -p magpie-server` checks it: `openapi::tests::the_document_names_this_build`), then the version of `tantivy` in `[workspace.dependencies]` of the root `Cargo.toml` (`=<version>`: our copy has the version of Magpie), then `cargo check --workspace` (`Cargo.lock`; it stops when the two differ). Check: `grep -rn '"version"' bindings/node/package.json bindings/node/npm/*/package.json` shows one number.
- `CHANGELOG.md`: the date, and what merged since it was written.
- What ships INSIDE a package must be right before the tag: the marks "Not in 0.1.0, it comes with the next release" in `bindings/node/README.md`, `bindings/node/index.d.ts`, `bindings/python/README.md`, `bindings/python/python/magpiedb/__init__.pyi`, `bindings/python/python/magpiedb/_types.py`, `bindings/python/python/magpiedb/__init__.py`, and the line "Version 0.1: the first release." of `crates/core/README.md`, go in the commit of the new version (the search line of step 7, on these files). npm, PyPI and crates.io show these files, and a published version never changes.
- `node bench/readme-check.mjs` says `0 wrong`: the benchmark numbers of `README.md` and `docs-site/benchmarks.mdx` are the ones of the raw result files. What must be measured again first: `docs/RELEASE-BAR.md`, part C.
- Release fixtures (D255): `testdata/stores/` must hold `v<SCHEMA_VERSION>-*` (`SCHEMA_VERSION` in `crates/core/src/span.rs`). If the format changed since, make them again first, by a decision in `docs/PLAN.md` (command in `crates/core/tests/fixtures.rs`). After release 1 they never change.
- Not in `ci`, so run them on the Mac on the commit of the release: the Grafana data source against two Grafana versions (Docker runs: `integrations/grafana-datasource/e2e/run.sh`, after `npm ci` in that folder), and the upgrade from the published 0.1.0 (`scripts/upgrade-from-release.sh`; its head says which build it needs).
- Commit, merge to `main`, wait for `ci` to pass. Then the tag:

```sh
git tag -a v0.1.0 -m "Magpie 0.1.0"
git rev-parse 'v0.1.0^{commit}' origin/main     # the same id twice: the tag is the commit whose ci passed
git push origin v0.1.0
```

## 2. The crates `magpiedb-tantivy` and `magpiedb`

`magpiedb` needs `magpiedb-tantivy` of the same version: our copy of Tantivy with small changes (`crates/tantivy/CHANGES-FROM-TANTIVY.md`). So the copy goes to crates.io FIRST. Cargo 1.90 and newer does it by itself when both are named: it uploads the copy, waits until crates.io shows it, then uploads `magpiedb`. The name `magpiedb-tantivy` is new: its first publish takes it.

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk   # this Mac only (AGENTS.md)
cargo publish --dry-run -p magpiedb-tantivy -p magpiedb     # ends with "warning: aborting upload due to dry run"
cargo publish -p magpiedb-tantivy -p magpiedb
```

By the workflow: `gh workflow run crate-release.yml --ref v0.1.0 -f publish=true`, then approve the job `publish`. By hand: the lines above.

If the second upload fails, the copy alone on crates.io does no harm: fix the cause and run `cargo publish -p magpiedb`.

The lines "ignoring test ... is not included in the published package" (one for each file of `crates/core/tests/`: 40 on 2026-12-05) are expected: the tests are not in the package (they need `testdata/` of the repo). So is the line "ignoring `package.build` entry `build.rs`": out of the package on purpose, the published crate refuses its test features `pieces-off-default`, `test-record-blocks` and `test-pieces-by-hand` (D340). Before the publish, `.github/package-check.sh` must end with `package-check: passed` (it builds against the package as a user of crates.io would; CI job `packages_pack` runs it too).

Check:
- <https://crates.io/crates/magpiedb> shows 0.1.0; <https://docs.rs/magpiedb/0.1.0> builds (some minutes).
- In a new folder: `cargo new try-magpiedb && cd try-magpiedb && cargo add magpiedb@0.1.0`, put the example of `crates/core/README.md` in `src/main.rs`, `cargo run`. It prints `1 spans with the phrase, 1 traces with a failed tool call`.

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
gh workflow run node-release.yml --ref v0.1.0          # with -f publish=true it also publishes, after your approval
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

Then the real publish. Since 0.2.1 the job `publish` of the workflow runs `publish.mjs` with trusted publishing. By hand there are two ways. **Staged (0.1.0):** with an npm granular token "Read and write (stage only)" (all packages, 7 days; it cannot publish by itself), `npm stage publish <tarball>` for the four platform packages, then for `magpiedb`. Then npmjs.com > Staged Packages: approve all five at once, with 2FA. No staged version can be installed before its approval, so nobody gets the main package without its binary. For 0.2.0 (2026-12-14) no token was needed: after `npm login`, `npm stage publish` took all five, and Anurag approved them on the website. **Direct:** `publish.mjs` (below) uploads with a one-time password at each upload.


```sh
cd /tmp/magpiedb-npm
node "$REPO/bindings/node/scripts/publish.mjs" .
```

It ends with `publish: done: magpiedb@0.1.0 and its four platform packages are on the registry`. Any other end is a stop: read its message. Never run `npm publish` in `bindings/node`: that folder has no binary, and its `prepublishOnly` stops it.

Check after:
- `npm view magpiedb optionalDependencies` lists the four at 0.1.0.
- In a new folder: `mkdir /tmp/try-npm && cd /tmp/try-npm && npm init -y && npm install magpiedb@0.1.0 && node <repo>/bindings/node/scripts/smoke.mjs` prints `smoke: ok`.

## 5. The GitHub Release, as a draft

```sh
gh release create v0.1.0 --draft --verify-tag --title "Magpie 0.1.0" --notes "See CHANGELOG.md"
gh release view v0.1.0 --json isDraft,tagName       # {"isDraft":true,"tagName":"v0.1.0"}
```

A draft is not public. Step 6 puts the server's files into it; you publish it at the end of step 6.

## 6. `magpie-server`: the downloads and the Docker image

Workflow `server-release` (`.github/workflows/server-release.yml`; every step is a command of `.github/server-release.sh`, which a person can run the same way).

**Once, before the release day** (from `main`, a dry run: nothing is uploaded or pushed). It has never run on GitHub: this first run is the first proof of the Linux x64 build and of the amd64 image, and of every build on GitHub's runners. While the repo is private, its 2 macOS jobs count 10 times their minutes (`.github/workflows/ci.yml`).

```sh
gh workflow run server-release.yml --ref main          # publish=false
gh run list --workflow server-release.yml --limit 1    # the run id
gh run watch <run id>
```

Every job must pass. What they do:

- `release_ref`: the cases of the publish gate (`.github/server-release.sh --self-test`); with `publish=true`, it also stops the run unless it is of the tag `refs/tags/v<version>`, `<version>` the one of `magpie-server`.
- `build` (4): each binary on its own system (`macos-latest`, `macos-15-intel`, `ubuntu-latest`, `ubuntu-24.04-arm`), symbols stripped. `macos-15-intel` is GitHub's last x86_64 macOS image (<https://github.blog/changelog/2025-09-19-github-actions-macos-13-runner-image-is-closing-down/>); `ubuntu-24.04-arm` works in private repos since 2026-01-29 (<https://github.blog/changelog/2026-01-29-arm64-standard-runners-are-now-available-in-private-repositories>). Linux: `cargo zigbuild` for glibc 2.17 (most Linux systems since 2014; the same floor as the npm and PyPI packages). The check for a test feature, then the archive (`pack` refuses a binary of another CPU, not stripped, one that needs a newer glibc or macOS 11.0+, or an arm64 macOS one without its code signature). Then `test`: unpack into a new folder, `--version` must name the version of the archive, start, send a trace, find it, the viewer, stop with SIGTERM (exit 0), start again with the data. On Linux the same again in CentOS 7 (glibc 2.17).
- `docker` (2): the image of each CPU on its own system from the release binary (`--build-arg BINARY=release`), then `image-test`: the user is the numbers `10001:10001` (named `magpie`; Kubernetes `runAsNonRoot` needs numbers) and owns `/data`, the health check passes, a trace is stored and found, `docker stop` ends with 0, the data is still there after a restart, and the health check passes with TLS on another port. The image is kept as a file for `publish`.

**On the release day**, after step 5:

```sh
gh workflow run server-release.yml --ref v0.1.0 -f publish=true    # the TAG, never a branch: a branch is refused
gh run list --workflow server-release.yml --limit 1
gh run watch <run id>
```

The job `publish` checks again (the tag; the 4 archives of the version and nothing else; `SHA256SUMS`; the layout, CPU, glibc or macOS floor and test-feature mark of each binary), refuses a release that is not a draft, uploads the 4 archives and `SHA256SUMS` to the draft, then pushes the tested images (the same layers as in their test) as `ghcr.io/magpiedb/magpie-server:0.1.0-amd64` and `-arm64`, and the tags `0.1.0` and `latest` for both CPUs.

Check, then make it public:

```sh
gh release view v0.1.0 --json assets --jq '[.assets[].name]'    # the 4 archives and SHA256SUMS
mkdir /tmp/try-server && cd /tmp/try-server && gh release download v0.1.0 -R magpiedb/magpie
shasum -a 256 -c SHA256SUMS                                     # 4 lines "OK"
tar -xzf magpie-server-0.1.0-macos-arm64.tar.gz && "$REPO/.github/server-release.sh" smoke magpie-server-0.1.0-macos-arm64/magpie-server
```

It ends with `server-release: smoke of ... passed`. (`$REPO`: the folder of this repo, at the tag of the release. The published 0.1.0 has an older start message: check it with the script of the tag `v0.1.0`.)

1. The first release only: GitHub makes a new image package private ("When you first publish a package, the default visibility is private", <https://docs.github.com/en/packages/learn-github-packages/configuring-a-packages-access-control-and-visibility>, read 2026-12-04). On GitHub: the organization `magpiedb` > Packages > `magpie-server` > Package settings > Change visibility > Public (an organization owner can do it; the organization's Settings > Packages must allow public packages). In the same settings, check that the package is connected to the repository `magpiedb/magpie` (the image has the label `org.opencontainers.image.source`).
2. Check as a stranger, without your login:

   ```sh
   docker logout ghcr.io
   docker pull ghcr.io/magpiedb/magpie-server:0.1.0
   docker buildx imagetools inspect ghcr.io/magpiedb/magpie-server:0.1.0     # linux/amd64 and linux/arm64
   "$REPO/.github/server-release.sh" image-test ghcr.io/magpiedb/magpie-server:0.1.0
   ```

   It ends with `server-release: image-test of ... passed`.
3. Publish the release: `gh release edit v0.1.0 --draft=false --latest`. Then the links of `docs/guide/quick-start.md` ("Download") work: try its commands once.

If the workflow stops before `publish`: nothing went out; fix, and run it again. If `publish` stops after the upload: the release is still a draft, the run can be repeated (`--clobber` replaces the files of a draft only).

## 7. Update the docs

A push to `main` deploys the docs site, so this commit goes to `main` right after the files of the release are out, not before: until then its commands would fail for a new user.

```sh
MARKS='not in 0\.1\.0|next release|next image|after 0\.1\.0|in 0\.1\.0|with 0\.1\.0'    # the last published version
grep -rnEi "$MARKS" README.md docs/guide docs-site deploy integrations skills scripts crates/server/docs/reference.md   # about 250 lines on 2026-12-12
grep -rnF "0.1.0" README.md docs/guide docs-site deploy crates/*/README.md bindings/*/README.md | grep -v "v0.1.0/LICENSE"   # download lines, image tags, sample answers
```

- Each mark goes, or becomes "since 0.2.0". The text of the old behavior goes with it.
- The install lines, the image tag, the URL of `scripts/send-trace.sh` (`v0.1.0` in `README.md` and `docs-site/index.mdx`) and the start message of the server get the new version. Run the first page again as a new user (`docs/RELEASE-BAR.md`, part B).
- `docs/guide/quick-start.md` part 0: the install script and the demo work from this release on. Take the first paragraph out, and make the demo the first step of `docs-site/quickstart.mdx` too.
- The release that the "Performance" part of `README.md` names, the product plan and the launch list (both in the private repo `magpie-internal`), and the Linear project.

## 8. A bad release

- crates.io: `cargo yank --version 0.1.0 magpiedb` (new projects cannot pick it; old lock files still can).
- PyPI: the project page > Manage > the release > Options > Yank.
- npm: `npm deprecate magpiedb@0.1.0 "<reason>"` (and the four platform packages). `npm unpublish` works only in the first 72 hours, and the version number can never be used again.
- `magpie-server`: say it at the top of the release notes (`gh release edit v0.1.0 --notes ...`), and do not replace its files. The image: leave `0.1.0`; `latest` moves to 0.1.1 with its release.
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

## What was checked for `magpie-server` (2026-12-04 and 05, macOS arm64, branch of launch item 14a)

Nothing was published, no tag was pushed, no workflow was run on GitHub: `server-release` has never run there. Every command below is in `.github/server-release.sh`, run on this Mac (Rust 1.99.1).

| what | check | result |
|---|---|---|
| the publish gate | `.github/server-release.sh --self-test` | 36 of 36 cases of the archives, 4 of 4 of `--version` (after the review of `8f9f890`; before it 35). The `--version` cases: the archive's version passes; another version, a version that only starts the same (`0.1.01`) and a program that fails are refused. Refused: a branch, a branch named like the tag, a tag of another version, the tag without `v`, an empty ref, a pre-release or empty version, no folder, an archive missing, an extra file, a wrong sum, `SHA256SUMS` without a line, the archives of another version, a binary of another CPU or format (3 cases, by `pack` and by `check`), one that needs glibc 2.28, one with no glibc version (musl or static), one not stripped, one that needs macOS 13.0, an arm64 one without a code signature (an x86_64 one without passes: Apple's linker makes it so), one with the mark of a test feature, an extra file in an archive, the binary without its x bit. Passes: the release tag with its 4 archives; `pack` writes the same bytes twice; owner 0, no AppleDouble file |
| the workflow | `actionlint` 1.7.12 with `shellcheck` 0.11.0 | no finding in `server-release.yml`; `shellcheck` finds nothing in `.github/server-release.sh` (sh) and `crates/server/dist/healthcheck.sh` (bash) |
| macOS arm64 | `build macos-arm64` (`MACOSX_DEPLOYMENT_TARGET=11.0`, symbols stripped) | 20,532,784 bytes; `vtool`: minos 11.0; `codesign -dv`: `flags=0x20002(adhoc,linker-signed)`; `nm`: 189 symbols left, 188 imports and the Mach-O header; `release-check.sh`: no test feature. Archive: 8,428,616 bytes |
| macOS arm64 | `test` of the archive: unpacked in a new temp folder | passes, exit 0: `/healthz` ok, the trace stored and found by text and by the failed tool call, the viewer 200, SIGTERM exit 0, after a restart the trace is still there, SIGTERM exit 0 |
| macOS arm64 | the commands of `docs/guide/quick-start.md`, "Download", on the local archive (`file://` for the GitHub link) | `shasum -a 256 -c`: OK; the folder holds `LICENSE`, `README.md`, `magpie-server`; `magpie-server --dir ./traces` from the `PATH` prints the start line of step 2 |
| macOS x64 (after the review of `8f9f890`) | `build macos-x64` on this arm64 Mac (target `x86_64-apple-darwin`, `MACOSX_DEPLOYMENT_TARGET=11.0`), `pack`, then `test` (with Rosetta 2) | 25,091,696 bytes; `vtool`: minos 11.0; `codesign -dv`: not signed (Apple's linker signs only arm64; the rule of `pack` before the fix refused it). Archive: 10,950,173 bytes. `test` passes, exit 0: `--version` names 0.1.0, then the steps of the macOS arm64 row |
| Linux arm64 | `build linux-arm64` on this Mac: `cargo zigbuild` 0.24.1, zig 0.17.1, target `aarch64-unknown-linux-gnu.2.17` | builds (aws-lc-sys and ring with zig too); 21,776,160 bytes, `file`: ELF aarch64, stripped; the only glibc version it names is 2.17. Archive: 9,339,167 bytes |
| Linux arm64 | `smoke` of the archive's binary in `centos:7` (glibc 2.17, arm64, Docker) | passes, exit 0 (the same steps as above) |
| arm64 image, the release way | `docker build --build-arg BINARY=release` with the Linux arm64 binary above in `dist/docker/linux-arm64/` (Docker Desktop 29.2.1, 4 CPUs, 6 GB) | builds in 4.5 s: the Rust stage is skipped, 21.8 MB of context. 44.5 MB to download (`docker image ls`, content size), 189 MB on disk. Layers: Debian 13 slim 110 MB, `ca-certificates` with `openssl` 12.8 MB, the server 21.8 MB, the health check. `image-test` passes, exit 0 (the same steps as the row below; a first try at 23:25 got "No such image" from Docker for an image that was there before and after: cause not found) |
| arm64 image, from the sources | `docker build -t magpie-server:source-test .` (`rust:1-trixie`, then `debian:trixie-slim`) | builds; 46.5 MB to download, 200 MB on disk. `image-test` passes, exit 0: the user `magpie` (uid 10001), healthy, a trace stored and found by text and by the failed tool call, the viewer 200, `docker stop` exit 0, after `docker start` the trace is still in the volume, then TLS on port 8443 (`--http-addr 0.0.0.0:8443 --tls-cert ...`): healthy, `/healthz` ok over https, `docker stop` exit 0 |

**After the merge of main (`5b8437f`, 2026-12-05):** the self-test, `build`, `pack` and `test` of macOS arm64, `build` and `pack` of Linux arm64 and its `smoke` in `centos:7`, both arm64 images and their `image-test` again: all pass, exit 0. Binaries 22,440,608 (macOS arm64) and 23,686,368 bytes (Linux arm64), images 45.8 MB (release way) and 47.9 MB (from the sources). `cargo check --workspace --all-targets`: no error; the server suite: 143 passed, 0 failed, 2 ignored, the 25 S3 tests SKIPPED (no MinIO). FINDINGS F96; raw: `results/server-release-14a/recheck-5b8437f.txt`.

**After the review of `8f9f890` (2026-12-05):** three fixes, each with a check that failed first. Only an arm64 macOS binary needs a code signature (the macOS x64 row). `test` checks that `--version` names the archive's version (macOS arm64 and x64 pass). The image's user is `10001:10001`: the image before the fix is refused by the new `image-test`, the new arm64 release image passes it (45.8 MB). Raw: `results/server-release-14a/review-fixes.txt`.

Not checked here: the Linux x64 build (the first proof is the dry run of `server-release` on GitHub), the amd64 image, the macOS x64 archive on an Intel Mac, the workflow on GitHub, the upload and the push.
