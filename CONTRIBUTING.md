# Contributing to Magpie

Thank you for your interest. Bug reports, small fixes and documentation changes are welcome.

Everyone who takes part in Magpie follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Report a bug

Open an issue with the bug form. Include the version or commit, your OS, what you expected, what happened, and the smallest steps that show it. Use made-up data: never paste real prompts, keys or customer text.

Security problems: do not open a public issue. Follow [SECURITY.md](SECURITY.md).

## Build and test

Requires stable Rust. The Node.js package also needs Node 24; the Python package needs [uv](https://github.com/astral-sh/uv).

```sh
cargo test --release -p magpiedb -- --test-threads=4   # the engine: unit, smoke and model tests
cargo test --release -p magpie-server                     # the server
cargo check --workspace --all-targets
.github/lint.sh                                           # no compiler warning, no clippy finding that can be a bug
```

Do not format files: the code is laid out by hand. `rustfmt.toml` turns `cargo fmt` off, so an editor that formats on save changes nothing.

The Node.js and Python commands, and the benchmark commands, are in [docs/agents/commands.md](docs/agents/commands.md).

## Make a change

1. For anything larger than a small fix, open an issue first and describe the problem.
2. Read the rules of the area you change: [AGENTS.md](AGENTS.md) links them (engine, storage, queries, server, bindings, benchmarks). They apply to people and AI agents alike.
3. Add a test that fails without your change.
4. Run the tests of the area you changed.
5. Open a pull request: what changed, why, and how you checked it.

A change to the schema or the tokenizer changes the file format; see "Cross-area facts" in [AGENTS.md](AGENTS.md) before you start one.

## Numbers and benchmarks

A number in this repository needs its source: a file in `results/`, a test, or a command a reader can run. A time counts only if the answer was checked. Timed runs need a quiet machine. Details: [bench/AGENTS.md](bench/AGENTS.md) and [docs/agents/lessons.md](docs/agents/lessons.md).

## Releases

Only the maintainer publishes packages and releases ([docs/RELEASE.md](docs/RELEASE.md)).

## License

By contributing, you agree that your contribution is licensed under [Apache-2.0](LICENSE).
