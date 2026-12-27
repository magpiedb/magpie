<a href="https://magpiedb.com">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs-site/logo/dark.svg">
    <img src="docs-site/logo/light.svg" alt="Magpie" height="44">
  </picture>
</a>

**The open-source trace store for AI agents.** Search every prompt and reply, find whole runs, and add up tokens and cost, in one Rust engine built on [Tantivy](https://github.com/quickwit-oss/tantivy).

[![crates.io](https://img.shields.io/crates/v/magpiedb?style=flat-square)](https://crates.io/crates/magpiedb)
[![npm](https://img.shields.io/npm/v/magpiedb?style=flat-square)](https://www.npmjs.com/package/magpiedb)
[![PyPI](https://img.shields.io/pypi/v/magpiedb?style=flat-square)](https://pypi.org/project/magpiedb/)
[![License](https://img.shields.io/github/license/magpiedb/magpie?style=flat-square)](LICENSE)

[Docs](https://docs.magpiedb.com) · [Quick start](https://docs.magpiedb.com/quickstart) · [Benchmarks](https://docs.magpiedb.com/benchmarks) · [Limits](https://docs.magpiedb.com/limits) · [Website](https://magpiedb.com)

![One agent run in the Magpie viewer: the model call, a failed tool call, and the word refund marked in the messages](docs/img/viewer.webp)

## Quick start

On macOS or Linux:

```sh
curl -fsSL https://magpiedb.com/install.sh | sh
magpie-server demo
```

If the installer prints an `export PATH` line, run it before the second command. Then open the address that the demo prints, and search for `refund`.

To keep your own traces, run `magpie-server --dir traces`. It listens on the standard OpenTelemetry ports, so an app on the same machine needs no address and no key. [Connect your app](https://docs.magpiedb.com/guides/opentelemetry).

## Features

- **Full-text search** by word, phrase, prefix or part of a word.
- **Questions about whole runs**, such as "a tool failed, then model X answered".
- **Sums** of tokens, cost and scores by model, user or time.
- **OpenTelemetry** over HTTP and gRPC, with the GenAI conventions.
- **Masking** of private data before it is stored (off by default).
- **One folder of files** for each store. No other database to run.

## Use it as a library

Like SQLite, it can run inside your app, with no server.

| Language | Install | Guide |
|---|---|---|
| Python | `pip install magpiedb` | [Python](bindings/python/README.md) |
| Node.js | `npm install magpiedb` | [Node.js](bindings/node/README.md) |
| Rust | `cargo add magpiedb` | [Rust](crates/core/README.md) |

## Performance

Magpie against the best of 13 other engines, on 3 data sets:

| Test | Magpie's result |
|---|---|
| Token sums per model | **3.3x to 13x faster** |
| The 50 newest spans with a common word | **1.3x to 3.4x faster** |
| Disk | **4% and 17% smaller** on two, 6.5% larger on one |
| Read one whole run | **Slower**: 0.64 to 0.98 ms, the best engine 0.013 to 0.13 ms |
| Load | **Slower**: 3.5x to 4.6x with the build before 0.1.0. Release 0.2.0 loads 3 to 7 times as fast |

Of the 8 queries, Magpie is the fastest in 3 on every data set, and in 1 more on two of them. All numbers, losses and limits: [Benchmarks](https://docs.magpiedb.com/benchmarks).

Measured on one AWS machine with a development build of 0.1.0, with `pieces` off: every text whole. After 0.3.0, Magpie stores repeated long text once by default. The Benchmarks page has both. Every answer was checked.

## Learn more

- [Run it in production](https://docs.magpiedb.com/operations/overview): keys, TLS, tenants, backups.
- [Limits](https://docs.magpiedb.com/limits): one writer for each store, no automatic failover. Read them before production.
- [Contributing](CONTRIBUTING.md), [code of conduct](CODE_OF_CONDUCT.md) and [security](SECURITY.md).

## License

[Apache-2.0](LICENSE). The folder `crates/tantivy` is our copy of Tantivy with a few changes, under the [MIT license](crates/tantivy/LICENSE).
