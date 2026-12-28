# AGENTS.md

Rules and verified facts for any AI agent (or person) that works in this repo. Read it before you change anything. Keep it short and true: when you learn something that would have saved you time or a mistake, add it to the file of its area in the same change.

## What this is

Magpie is a trace store for AI agents: full-text search over prompts, whole-trace queries, and sums, in one engine. Rust core on Tantivy. It is a product in progress, not a scratch repo.

Magpie is for any company, not for one framework (Anurag, 2026-11-29). The main doors are OpenTelemetry (`magpie-server`) and the library (Rust, Node, later Python). Framework adapters are thin and optional, and none is in this repo. Never publish anything with the Mastra name: no release workflow publishes such a package (Anurag, 2026-11-29). Learn from other products (Langfuse, LangSmith, Datadog, Braintrust, Mastra) through public docs and open code only; never copy private company code or details into this repo.

- Names (2026-11-29): the product is Magpie. In the package shops the name is `magpiedb`, because `magpie` is taken on crates.io, npm and PyPI: the Rust crate `magpiedb` (`crates/core`; before: `magpie-core`), the npm package `magpiedb` with `magpiedb-<platform>` binaries, the PyPI package `magpiedb` (`import magpiedb`). The server stays `magpie-server`. Old sections of `docs/FINDINGS.md` and files in `results/` keep the old names.
- Plan: `docs/PLAN.md` (engine decisions D1.., stop conditions). The product plan, the launch list and the market notes are in the private repo `magpie-internal`, not here.
- Release: `docs/RELEASE.md` (only Anurag publishes). One version line: `[workspace.package]` of `Cargo.toml`, `bindings/node/package.json` and `bindings/node/npm/*/package.json`.
- Every measurement: `docs/FINDINGS.md` (F1..), raw files in `results/`.
- Work items: Linear, personal workspace "Anurag Ojha", team `ANU`, project "Magpie".

## What we believe (Anurag, 2026-12-01)

- Proof, not assumption. You are a model: never assume. Read the code, read the docs, look on the internet, run it.
- Prove the worst case for real: the data set that loses, the crash at the bad moment, the rival with its best settings.
- Scale, not short-term happiness. Architecture and foundation, not random change.
- A product, not a project: a company must be able to run it for years (failure, upgrades, security).
- A measured loss gets a plan to win, never "close".
- If you need a resource (a machine, an account, a key), ask for it.
- A bug: first reproduce it (a test that fails), then fix it, then a review by another model, then merge. Never fix a bug you did not see fail.
- A rare case does not delay the product (Anurag, 2026-12-02). After a review, fix at once what can lose an accepted write, give a wrong answer, damage a store or open a security hole on a path that a normal user takes. A case that needs an input no real client sends (extreme nesting, a file made by hand, a record of a build that was never published) and hardening with no known way to fail go on the list in Linear ANU-81, with a limit line in `docs/FINDINGS.md`. No new review round for those alone.

## Rule 1: no claim without proof

This repo exists to show numbers to other people. A wrong number is worse than no number.

- A number goes into a doc only with its source: a file in `results/`, a test, or a command a reader can run.
- A time counts only if the answer was checked as correct. A wrong answer is a FAIL, not a time.
- If you did not measure it, write "not measured" or "OPEN". Do not estimate and present it as a result.
- Before you state a fact about the code or the repo, look: read the file, run the command. Do not answer from memory of an earlier state. Files change between sessions.
- State limits next to results: one machine, synthetic text, what was not tested.
- Numbers from other vendors are reference points with a link, never "we beat X" unless we ran X ourselves on the same data.
Past mistakes, each with its lesson: `docs/agents/lessons.md`. Read it before you write a number, a comparison with another engine, or a test script.

## Write for a reader: never a wall of text (Anurag, 2026-12-14)

For every page, changelog, release text and comment. CI checks the pages for users: `docs/agents/check-walls.py`.

- One block (paragraph, list item, table cell) has one idea and at most 60 words.
- A package page or a README has at most 500 words: what it is, install, one example with its output, a table of links, the limits that matter. Details go to the docs site.
- Never add a fact to the end of an old list. Ask who needs it and where they look. A rare case goes to a reference page.
- Not sure how? Read three good pages first (better-sqlite3, Polars, Stripe). Docs site: `docs-site/STYLE.md`.

## Rule 2: timed runs need a quiet machine

- Run timed benchmarks one at a time, with nothing else running: no builds, no tests, no other agents.
- On macOS every commit and every `Durability::Disk` write does a full disk flush (`F_FULLFSYNC`). It slows every other writer on the machine. A test suite that runs in parallel makes write numbers wrong by 4x or more.
- Subagents may build and run small tests in parallel. They must not run timed benchmarks. The main session runs those after the agents finish.
- Check the power first: `pmset -g batt` must say `AC Power`. On battery the one-core scale generator was 32% slower (F18, F21). The loads and queries were not slower on battery, but runs from two sessions on this laptop still differ by 10 to 20%: compare only runs made back to back in one session (F21).

## What to read

Codex does not load a sub-folder file by itself: open the files of your area before you start. Claude loads `<folder>/AGENTS.md` when it touches a file there, but not the `docs/agent-*.md` files: open those too.

| Before you change or review ... | read ... |
|---|---|
| the engine | `crates/core/AGENTS.md` |
| writes, commits, merges, drops, deletes, masking | `crates/core/AGENTS.md`, then `crates/core/docs/agent-storage.md` |
| queries, sums, scores, the tokenizer | `crates/core/AGENTS.md`, then `crates/core/docs/agent-queries.md` |
| pieces (ANU-72) | `crates/core/AGENTS.md`, then `crates/core/docs/agent-pieces.md` |
| the pack (ANU-157) | `crates/core/docs/pack-join.md`: it names the pages |
| the server | `crates/server/AGENTS.md` |
| the web viewer (`web/viewer/`, its build in `crates/server/viewer/`) | `web/viewer/AGENTS.md` |
| S3 | `crates/s3/AGENTS.md` |
| Node, Python, `testdata/` | `bindings/AGENTS.md` |
| benchmarks, data sets, results | `bench/AGENTS.md` |
| stress runs | `stress/AGENTS.md` |
| the docs site, `skills/` | `docs-site/AGENTS.md` |

## Cross-area facts

- One store = one directory = one writer process. A second writer is refused. Read-only opens are fine.
- A change to the schema or tokenizer changes the file format: bump `SCHEMA_VERSION` in `crates/core/src/span.rs`.
- The door (D250, D251): every way to open or change a store folder (the core, S3, a tool) first reads its compatibility number (`store.json` and both commit payloads, `crates/core/src/door.rs`) and refuses another one before it changes a byte. A change of `SCHEMA_VERSION` refuses the fixtures in `testdata/stores/`: make them again by a decision (D255), never edit an expected file.
- `Span` and `Score` refuse unknown JSON fields, and the write log stores them as JSON. Renaming or removing a field makes old log records unreadable, and `open` then refuses the store (D25). Add fields with `#[serde(default)]`; never rename one without a migration.
- A result file must never hold text of a real data set (a needle, a sample row, a preview): real chats and real agent runs are in `real-wildchat`, `real-swe-smith` and `real-lmcache`. Write a hash and the counts. Check new result files before the first commit: a commit that was pushed cannot be taken back.
- Tantivy is our own copy of 0.27.0 (`crates/tantivy/`, `CHANGES-FROM-TANTIVY.md`). Read it, never assume what an API does.
- The JSON shape of every query type is in `crates/core/src/query.rs` and `session.rs` (serde attributes). A change there changes Node, the server and Python. `testdata/query-examples.json` is run by `cargo test -p magpie-server`, the Node tests and the Python tests: run all three.
- Masking of private data (D77, `crates/core/src/mask.rs`) runs in ONE place: `Store::add` and `Store::write_scores`, before `self.record(..)` makes the log record. Never mask later, and never add a write path that does not go through these two (but `Store::replay`, of an upgrade): the log, both indexes, the summaries, the previews and the exports must only ever see masked text. Replay never masks (the records are masked), so a store opens with any policy or none.
- Every `uses:` of `.github/workflows/` is pinned to a full commit SHA with its version as a comment (`actions/checkout@<sha> # v4.4.0`). Get the SHA with `gh api repos/<owner>/<repo>/git/ref/tags/<tag>`; an annotated tag (`object.type` `tag`) is followed with `git/tags/<sha>` to its commit.
- When a rule changes, search every reference copy of it: `crates/core/tests/model.rs`, `stress/src/main.rs`, `bench/SPEC.md`, the package READMEs. Two helpers once changed one rule in two ways, and the crash test failed on every kill (`docs/agents/lessons.md`).

## Commands

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk   # this Mac only: default SDK is newer than the linker
cargo test --release -p magpiedb -- --test-threads=4   # unit + smoke + model test (about 1.5 min)
cargo test --release -p magpie-server                     # GenAI mapping, OTLP HTTP/gRPC, query API
bench/magpie/run.sh dev zstd9-b1048576   # exit 1 on a wrong answer
bench/magpie/run.sh dev zstd9-b1048576 live
(cd bindings/node && npm ci && npm run build && npm test)   # Node package
(cd bindings/python && uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" && .venv/bin/maturin develop --release --uv && .venv/bin/python -m unittest discover -s tests)   # Python package
cargo check --workspace --all-targets
```

All commands: `docs/agents/commands.md`.

## Layout

```
crates/core/        the engine
crates/tantivy/     our Tantivy
crates/server/      magpie-server (viewer/: the built web viewer, committed)
crates/s3/          magpie-s3
bindings/           Node, Python
web/viewer/         the web viewer of magpie-server (React, Vite; pnpm)
integrations/       Grafana plugin
bench/              benchmarks, data sets
stress/             stress tests
results/            raw result files. Never edit by hand.
testdata/           shared query examples
docs/               plans, findings; agents/: commands, lessons
```

## How to work

1. Pick or create the Linear ticket. First call `whoami` on the Linear tool and check the workspace is "Anurag Ojha". Never write to another workspace.
2. Make the change. Add or extend a test that fails without it.
3. Run the tests of your change and `bench/magpie/run.sh dev zstd9-b1048576` (`... live` too if writes changed). GitHub runs the whole suite: the PR; for `crates/core` also `gh workflow run ci --ref <branch> -f only=macos`.
4. If behaviour or numbers changed: update `docs/FINDINGS.md` (a new F section, never rewrite old results), `docs/PLAN.md` for decisions.
5. Commit with a message that says what and why. Push the branch. Merge to `main` by fast-forward when the tests pass. Never force-push. Never commit secrets, `data/`, `target/`, or stores.
6. Update the Linear ticket. When a part of the product changes status (built, published, planned), also change its box in `docs/img/architecture.py`, run it, and put the new pictures and status in the Linear project description (PNG copies: the command is in the script). Anurag reads the project page to know where the product is, so keep its words simple.

After a change of an instruction file: `python3 docs/agents/check-split.py`.

## Keep the machine safe

- Check free disk before a big run. The scale harness refuses to start without room and stops itself; keep those guards.
- Delete test stores when done (`bench/*/index`, `bench/scale/work`, `stress/work`, `bench/*/.data`).
- Docker Desktop holds about 8 GB of RAM. It is only needed for the other-engine harnesses. Quit it when not in use.
