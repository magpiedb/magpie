# crates/core: the engine (`magpiedb`)

Read the root `AGENTS.md` first. This file has the facts of the whole engine. For your part, open one more file: the write path, commits, merges, drops, deletes, masking: `docs/agent-storage.md`; queries, lists, sums, scores, the tokenizer: `docs/agent-queries.md`; pieces (ANU-72): `docs/agent-pieces.md`. Commands: `docs/agents/commands.md` in the repo root.

```
crates/core/        magpiedb (the Rust crate): the engine (lib). tests/smoke.rs, tests/model.rs; src/mask.rs + tests/mask.rs: masking of private data before the write log (D77); src/cut.rs: the cut of a long text into pieces, the one copy of the rules (D84); tests/pieces.rs: the file format of pieces, schema 10 (D80 to D82), and the cut with every piece own behind a test switch (ANU-72 build step 2, D84 to D88, F58)
                    ANU-72 build step 3, gates 1 and 2 (F60, D90 to D96): schema 11; src/cut.rs also has the identity of a piece; src/scan.rs: the scan search of pieces behind a test switch, and the test-only list of the pieces of a store; tests/pieces.rs also has the gap of 64 with its guard and the scan search
```

## The store

- One store = one directory = one writer process. A second writer is refused. Read-only opens are fine. (also in the root file)
- An open writer store holds 21 threads and about 7 MB before any write, whatever the `Options`. macOS stops a process at 6,144 threads: the 293rd open store failed, and then commits of open stores failed too (F25). Never open stores without a limit (the server's tenant router has `--max-open-tenants`).
- A store is TWO Tantivy indexes with one schema: spans in the store folder, and `traces/` with the trace summaries, the scores, the saved-sum rows and one commit record. Told apart by `doc_type` (span 0, summary 1, score 2, commit record 3, saved-sum row 4, session row 5).
- `magpiedb::internals` (`#[doc(hidden)]`) gives the bench the store's tokenizer and schema (`analyzer`, `WordTokenizer`, `schema()`, `SpanDocs`). It is not an API: nothing outside this repo may use it.

## File format, contracts, Tantivy

- A change to the schema or tokenizer changes the file format: bump `SCHEMA_VERSION` in `crates/core/src/span.rs`. (also in the root file)
- `tests/scores.rs` (`old_scores_stay_valid`) has the schema version as text. Change it with `SCHEMA_VERSION`.
- `Span` and `Score` refuse unknown JSON fields, and the write log stores them as JSON. Renaming or removing a field makes old log records unreadable, and `open` then refuses the store (D25). Add fields with `#[serde(default)]`; never rename one without a migration. (also in the root file)
- The JSON shape of every query type is in `crates/core/src/query.rs` and `session.rs` (serde attributes). A change there changes Node, the server and Python. `testdata/query-examples.json` is run by `cargo test -p magpie-server`, the Node tests and the Python tests: run all three. (also in the root file)
- Term dictionary is FST (Tantivy default). Do not turn on the `quickwit` feature: it switches to sstable, which was 10 to 20x slower on warm text queries (FINDINGS F15, F16).
- `INDEXED` on a number field turns fieldnorms on: 1 byte per document per field.
- Zstd for column dictionaries is on already (Tantivy default feature `columnar-zstd-compression`).
- Tantivy version is pinned (`=0.27.0`). Check its source in `~/.cargo/registry/src/*/tantivy-0.27.0` before you assume how an API behaves. (also in the root file)

## Tests

- A planted bug that the model test catches can be caught by luck. After any change of the generator, plant the bugs again. Each rule needs a kind of its own that is made often (`INSIDE_KINDS`, test `inside_text_kinds`).
- A test must not need a write rate: other agents' disk flushes make writes 5 times slower. Wait for a count of writes.
- A test that reads every file of an open store must skip a file that is gone at the read: Tantivy removes temporary files (`.managed.json.*.tmp`) at any time.
- A `\u2028` typed in a tool command can arrive as the raw character. Write `\u{2028}` in Rust and JS and `\N{LINE SEPARATOR}` in Python, then scan the changed files for the raw character.
- A `\u0040` typed in a tool command arrives as `@` (as with `\u2028`, above): build such a text with `chr(92)` in Python, or write the file with the editor tool, then grep the file for it.
- See `bindings/AGENTS.md`: the order of the shared query examples.
- See `crates/server/AGENTS.md`: `data/` folders are never committed.
