# Changelog

Every package of a release has the same version: `magpiedb` for Rust, Node.js and Python, and `magpie-server`.

## Unreleased

### Repeated text is stored once, by default

An agent sends its whole chat again with each call. Magpie now keeps a repeated piece of a long text one time. Every read gives the whole text back, and every search finds the same. Up to 0.3.0 this was the option `pieces`, off by default.

- **Smaller stores.** All seven test data sets are smaller with it, by 1% to 78%: [F168](docs/FINDINGS.md). Text that never repeats is written as before.
- **Nothing to do.** The store format is the same, so there is no upgrade step, and 0.3.0 can open the store again. Texts that are in a store stay as they are. New texts share.
- **To turn it off:** `--pieces off` on `magpie-server` and `magpie-server import`, and `pieces: false` in Rust and Node.js, `pieces=False` in Python. The old `--pieces` alone still works.
- **A wrong value is refused.** `--pieces=no` meant "off" with no message. Now the server says that it takes `on` or `off`, and does not start.

What it takes:

- **Memory for writes.** At most 128 MiB more for a store with very many open traces, and about 64 MiB for all stores of a process together ([write memory](https://docs.magpiedb.com/operations/errors-memory#write-memory)). A quiet store gives it back after 15 minutes.
- **A very small store can be larger:** 29 KB for 1,000 spans of real chats: [F173](docs/FINDINGS.md).
- **Fast loads need more memory.** A load on several threads starts at a limit of about 1.4 GB, before 1.2 GB. For `magpie-server import` it is `--memory-mb 1434`, before 971. With less, it loads on one thread.

### Faster

