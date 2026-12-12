# Our copy of Tantivy

This folder is [Tantivy](https://github.com/quickwit-oss/tantivy) 0.27.0 with the changes below. The commit "The source of Tantivy 0.27.0 as published on crates.io, not changed" holds the untouched source: `git diff <that commit> -- crates/tantivy` shows every line of ours. `crates/tantivy/upstream.sh diff` shows the same against the crate on crates.io, with no history needed.

**Why a copy.** The load of agent runs needs two things inside the writer of Tantivy, which it has no place for from outside (decisions D-T-1 to D-T-3 in `docs/PLAN.md`). We do not wait for a release of somebody else, and a crate on crates.io cannot use a `[patch]` or a crate that is only a folder.

**The names.** The package is `magpiedb-tantivy` (the name `tantivy` is taken), the library is still called `tantivy`, so no `use` line changes:
`tantivy = { package = "magpiedb-tantivy", path = "crates/tantivy", version = "=<the version of Magpie>" }`. It has the version of Magpie: every release publishes both, the copy first (`docs/RELEASE.md`).

**The license.** MIT, as Tantivy (`LICENSE`, `AUTHORS`, both unchanged). Our changes in this folder are under the same license.

**The file format does not change.** A store written by this copy is read by Tantivy 0.27.0 and the other way round. The smaller crates (`tantivy-columnar`, `-stacker`, `-common`, `-bitpacker`, `-sstable`, `-query-grammar`, `-tokenizer-api`) are the published ones, pinned to their exact versions.

## The changes

| # | what | files | why | test |
|---|---|---|---|---|
| 0 | The package: the name, no `jitexpr` feature (experimental, off by default), no benches, examples, book and CI files | `Cargo.toml`, `README.md` | see above | the tests of Tantivy |

## The tests of Tantivy

`crates/tantivy/upstream.sh test` runs them: one command, the fail points too. All of them apply. Upstream ignores 8 tests itself, and the tests of its features `quickwit` and `jitexpr` are not built (we use neither).

## A newer version of Tantivy

`crates/tantivy/upstream.sh take 0.28.0` merges it into our copy, file by file, and says where it needs a hand. The head of the script has the steps after it.
