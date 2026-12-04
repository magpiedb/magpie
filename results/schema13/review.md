**MERGE — no blocker or major defect found in the schema-13 production change.** The removed inverted indexes have no remaining reader in the reviewed Magpie paths. There is one new minor error in the developer guidance, and pre-existing tool/test limitations described below. None establishes lost accepted writes, incorrect public query answers, store damage, or a security regression from this branch.

Reviewed `90ba815a768808954e3d70d02ec568c9f1b12c61` against `5feeb1e04a988484ce6503715573cd25fadb9f6b`. Fetch confirmed the requested `origin/main`. Work was read-only in `/Users/anuragojha/magpie`; execution and temporary test edits used detached `/tmp/review-s13`, with `/tmp/review-s13-target`. No commit, push, ticket update, or contact with others. This report's source references are relative to the reviewed commit, unless explicitly marked as the base or Tantivy source.

**Findings and disposition**

1. **Minor, introduced: the added rule about term queries is false.** `crates/core/AGENTS.md:33` says a term query of either removed-index field finds nothing. On the actual schema-13 clean fixture, an unscored `TermQuery(parent_span_id, "root")` returns `SchemaError("Field ... is not indexed.")`, while `TermQuery(tr_root_span_id, "root")` returns **6**, through the fast-column range fallback. `TermSetQuery` errors for both. Direct `SegmentReader::inverted_index` does return an empty dictionary for both. This matters because these are instructions for future query implementations.

   Proof: independent `term_query_behavior_on_unindexed_fields` in `/tmp/review-s13-probes.rs`; output `/tmp/review-s13-term-behavior.log`. The probe opens the v13 fixture directly through Tantivy, without changing it. Tantivy 0.27.0 source: `src/query/term_query/term_query.rs:96` rejects an unindexed field in `specialized_weight`; `:126` first allows an unscored fast-field equality range; `src/query/range_query/mod.rs:13` includes strings; `src/query/set_query.rs:42` rejects unindexed fields; `src/index/segment_reader.rs:248` supplies the empty inverted index. Smallest fix: say precisely “no inverted index”; distinguish the direct dictionary, `TermQuery`, and `TermSetQuery` behavior. No current Magpie query relies on the inaccurate rule.

2. **Minor, pre-existing: the ignored `disk::merge_one` tool bypasses the compatibility door and rewrites an old store.** `crates/core/src/disk.rs:1023` reads `DISK_STORE`, then `:1025–1033` directly opens each Tantivy index, creates a writer, merges, and garbage-collects. There is no Magpie compatibility check. A schema-13 test binary given a disposable copy of the genuine base `v12-clean` fixture succeeded, merging **4 → 1 segments in each index**. It changed both `meta.json` and both `.managed.json`, removed **54** files, added **12**, and left `store.json.compat = 12`.

   Proof: `/tmp/review-s13-merge12.log` and hash maps `/tmp/review-s13-merge-before.json`, `/tmp/review-s13-merge-after.json`, summarized in `/tmp/review-s13-merge-diff.json`; executable command below. `git diff 5feeb1e 90ba815 -- crates/core/src/disk.rs` is empty. This disproves a literal “every tool refuses before mutation” claim, but is not a newly introduced production open-path regression. The tool is explicitly an ignored diagnostic for a **copy** of a store. No loss of document contents was established. Smallest fix: acquire the Magpie writer lock and run the door before either raw index writer; retain the lock across both operations. Track as later work under the supplied rare-path rule; do not broaden the schema change solely for this.

3. **Minor, pre-existing test defect: `model_small`'s coverage counters are shared with unrelated model tests.** `crates/core/tests/model.rs:3075` and `:3268` declare process-global score and aggregate shape counters. `count_score_shape` (`:3094–3132`) and `count_shape` (`:3408–3464`) increment them for queries checked by other tests too. `model_small` reads their global denominator and numerators at `:4755–4770` and demands at least 1% for every shape. Another test can add many ordinary queries and few instances of a rare shape, making this assertion fail even though every checked engine answer was correct. The reads are not a single snapshot while another test is still incrementing them. This exact source is unchanged from the base; the existing warning is also in `crates/core/docs/agent-queries.md:57`.

   This is a coverage-accounting defect in the test harness, not proof of an engine result defect. Smallest fix: accumulate coverage per test/run and combine only that test's seed-worker counts before checking its floors. Thread-local counters alone are insufficient unless counts from `par`'s worker threads are returned to the owning test. The original F80 failure cannot be assigned to this mechanism: its command ran only `model_small`, and its panic text was discarded.

**Reader audit: no public query that silently loses results was found**

The production schema change is `crates/core/src/span.rs:665` (parent ID retains storage), `:706` (root ID retains its raw string column), and `:764` (version 13). The field order is unchanged. Both indexes use this schema. `tr_id` retains its original indexing option. Searches covered constants, field members, literal names, schema name resolution, term constructors, dictionary access, public query structs, and adapters in `crates`, `bindings`, `stress`, and `bench`.

| Path | Exact implementation and conclusion |
|---|---|
| Span fetch/export and parent links | `span.rs:915–917` writes `is_root` and the stored parent; `:1111` reads the parent from the stored document. `export.rs:138` / `:245–247` reads it with `ParentOf` for `trace_spans`. `get_trace`, `get_span`, and export retain the stored value. No parent-ID postings are consulted. |
| Root selection | `trace.rs:255` derives `is_root` from the incoming parent value; `Running::summary` at `:606` chooses the root from facts. The root ID is written to the summary at `:739`. |
| Root filtering/join | `query.rs:1053` uses the summary name when sufficient. Otherwise `root_join` at `:1184` queries indexed `is_root`, collects trace numbers and span IDs, and `RootIn::scorer` at `:2739` reads the retained root-ID column. Multiple roots and rootless traces take this latter route. |
| Trace list and long previews | `query.rs:1760` opens the retained root-ID column; `:1226` reads it for the long-preview fallback. Session preview paths reuse the trace preview implementation. |
| Score aggregation by root attribute | `score_agg.rs:387` gets root IDs from the column; the root-span collector at `:397` joins against span IDs/trace numbers and the indexed `attributes` field. No root-ID inverted index. |
| Exact, text, and attribute filters | `query.rs:1394–1510` maps typed filter fields to fixed field handles. Attribute paths always start with `Term::from_field_json_path(fs.attributes, path, true)` at `:1473`. A key named `parent_span_id` or `tr_root_span_id` remains inside the attributes index. User text goes to input/output or error fields, not a free-form Tantivy query parser. |
| Dynamic field lookup | `Fields::new` uses internal constants; `store.rs:2775` resolves a fixed numeric/bool list for copying documents. Group-by string names are closed enums; group-by attribute names stay within the attributes field. No external name chooses one of these two internal fields. |
| Server / Node / Python | Server OTLP mapping sets the span's parent value (`crates/server/src/genai.rs:215–267`). Node (`bindings/node/src/lib.rs:135–157`) and Python (`bindings/python/src/lib.rs:138–153`) parse the same core filter/query types and call core methods. Neither implements separate ID term queries. |
| S3 / stress / benchmark | S3 supplies directories to the core reader. Stress and bench generate parent values and check returned spans/roots; their uses do not access the removed Magpie indexes. The standalone Tantivy comparison harnesses have their own schemas. `disk::idlists` reads the stored parent (`disk.rs:561`); its experimental index is separate. |

Independent adversarial probes used attributes named `parent_span_id`, `tr_root_span_id`, `parentSpanId`, and `rootSpanId`, with one-root, two-root, and rootless traces. They checked exact attribute counts, root filters that must exclude nonroots, 500-character previews, score aggregation by each root attribute, delete-by-child-attribute, purge, reopen, delete-user, and delete-session. Each scenario ran with pieces off and on. Unknown top-level parent/root filter members were rejected rather than silently ignored. See `/tmp/review-s13-probes.rs` and the verification results below.

The retained `tr_id` terms are still needed: trace-filter construction (`query.rs:978`), `in_ids` (`:1166`), `summary_addrs` (`:1249`), writer numbering (`store.rs:1383`, via the summary lookup), replacement of the old summary (`:2395`), deletion by trace-ID set (`store/delete.rs:247`), and score aggregation's trace-summary join. This branch does not remove them.

**Delete, purge, retention, and WAL audit**

`store/delete.rs:240–259` resolves users/sessions from their indexed span fields, trace IDs from `tr_id`, and filters through the same trace planner used by reads. `delete_inner` at `:276` deletes span and summary documents by **trace number**, with score cascades through indexed `trace_id`/`sc_session`; `finish_delete` at `:388` repairs a split commit by finding span trace numbers with no live summary. There is no “delete children by parent ID” operation.

Legacy single-trace deletion uses `trace_id` in both indexes (`store.rs:1733–1737`); upsert matches trace ID and span ID (`:1567–1568`). Retention uses timestamp columns and trace numbers (`store.rs:2177`). Purge rewrites documents selected by live/deleted document bits and merge plans (`store/delete.rs:182`), not a parent/root term. Rebuild copies the stored parent as an ordinary stored field (`store.rs:2797–2814`).

The WAL codec and operation types are unchanged by this diff. Replay (`store.rs:3738–3759`) dispatches spans through `prepare_spans`, old `DeleteTrace` through the same trace-ID deletion, `DropBefore` through retention, and `Delete` through `delete_traces`. The schema-13 store does not automatically replay a schema-12 directory: the door runs at `store.rs:3555`, before spool cleanup, index opening, `Wal::open` (`:3622`), or replay. Both genuine `v12-clean` and `v12-damaged` were independently tested through writer, read-only, and `open_on` opens with complete before/after byte comparisons. A manually transplanted log is not an upgrade path tested here; no removed-field term is encoded or reconstructed by the replay code.

**Door and fixtures**

Core writer: non-truncating writer lock (`store.rs:3506–3513`), then `door::look`, then mutations. Read-only: door at `:3534`. `open_on`: optional store record at `:3827–3831`, then `Follow::newest` checks both payloads (`:3194`) before Tantivy readers. `door.rs:92–140` checks the record and both commit payloads; `store.rs:2921` compares their number with the same `SCHEMA_VERSION`. A newly created empty lock file is the documented exception to “no mutation.”

Server local/import/tenant paths call `Store::open` (`crates/server/src/main.rs:350`, `:558`; `tenants.rs:82`). Node and Python opens call it too. The server compatibility helper's new `this_build` has one call chain from `newer_fixture`; its fixed temporary tag is not concurrently reused by another test in that file. I found no new race in that helper.

S3 source inspection: `Manifest::check` validates both payloads (`crates/s3/src/lib.rs:124–128`); `prepare` checks the local folder at `writer.rs:267` and every selected manifest at `:278` before probes, claims, and downloads; restore checks the manifest before creating the destination (`:128`); the production reader checks it before creating its cache (`reader.rs:173–174`) and before updates (`:217`). Live S3 behavior was not rerun.

The universal no-byte claim has **pre-existing limits**, beyond finding 2: `prepare` uses truncating `File::create(s3-writer.lock)` at `writer.rs:259` before the door, so a nonempty lock file would be truncated; normal locks are empty. The prototype `lazy` and `pull` commands call `fresh_dir(cache)` before validation (`crates/s3/src/main.rs:116`, `:164`), so an empty cache directory can be created on refusal. Neither observation establishes alteration of accepted store data, and neither was introduced here. They should not be described as independently rerun S3 tests.

All **203 listed fixture-file hashes** match; adding `SHA256SUMS` itself gives F80's **204 files**. Every expected answer file of `v13-clean` and `v13-damaged` is byte-identical to its counterpart at the exact base commit. Each `seed.json` changes only `format`. Fixture lengths match F80: clean **141,343** bytes, damaged **137,395**, newer **98,883**; base clean **142,820**, damaged **138,742**. The fixture-maker test independently regenerates the expected outputs from the writes (`tests/fixtures.rs:347–360`). This supports the generated-fixture claim; artifacts cannot establish which historical editor or command was used. There is no changed expected answer concealed by regeneration.

**F80 and result provenance**

`table.py` regenerated `TABLES.md` and `summary.json` with **no diff**. An independent audit script checked every raw-part pair, saved-byte subtraction, percentage, field-byte sum, residual, and ledger count. `/tmp/review-s13-audit.py` reproduces these checks against a checkout; `/tmp/review-s13-audit.json` records the result.

| Dataset / mode | Saved file bytes | Rounded percent | Assessment |
|---|---:|---:|---|
| small / off | 4,610,699 | 0.890% | Supported |
| small / on | 4,630,542 | 0.900% | Supported |
| heavy / off | -43,375,854 | -2.182% | Supported raw arithmetic; segment counts differ, explicitly not a schema comparison |
| heavy / on | 29,611,056 | 2.402% | Same limitation |
| heavy / off-one | 510,269 | 0.026% | One segment per index in both builds |
| heavy / on-one | 543,217 | 0.047% | One segment per index in both builds |
| real-wildchat / off | 5,516,311 | 0.938% | Supported |
| real-wildchat / on | 5,492,521 | 0.949% | Supported |

All new field-byte totals are zero. For equal-segment rows, “saved minus the two” ranges from **-20,527 to +27,720 bytes**, with the largest absolute percentage **0.003546%**, consistent with the stated 0.004% bound. The prose's **196,034-byte** heavy trace-index reduction is specifically `tantivy.traces.total`; summing trace-folder file lengths gives **196,318** instead. Both are available in the files; the prose would be clearer if it named Tantivy's segment accounting for this sentence.

The Quickwit reference **477,106,176** is present in `results/quickwit-default-small.json`; subtracting it from **509,786,590** gives **32,680,414**, and the base gap is **37,310,956**. F80 labels this allocated-byte-versus-file-length limitation and does not claim a measured win. I did not rerun Quickwit or verify a current vendor claim.

`query-checks.json` contains **12 runs and 152 checks**, all `ok=true/status=ok`. Pairing base/new runs gives the same query IDs and count lists for all **76 pairs**. Four small runs have 22 checks and eight other runs have eight. These are checked-in measurement evidence, not 152 independently re-executed benchmark queries. `-one` loads have no query ledger; F80 says so. Fresh-load measurements compare **b001f2a**, not the requested **5feeb1e** baseline; F80 explicitly labels that and separately describes the post-rebase suites. No speed claim follows from these data.

The planted-bug file records seven mutations, each detected by at least one relevant test even when bug 1's unexplained `model_small` failure is excluded. I inspected the mutations and commands but did not independently rerun all seven. Suite totals in F80 have runnable commands, but their original complete output is not checked into this result directory. They remain author-reported suite results except for tests rerun below.

Privacy audit: all JSON string-bearing locations in `results/schema13` are metadata, paths, query IDs/status, mode names, or SHA-256 strings. `parts-*.json` has string values only for its fixed `what`, store path, and raw-file path; corpus-derived values are numeric counts/lengths. The query ledger stores note hashes/lengths, never notes or rows. The JSONL mutation file contains fixed source snippets and test names. No real-WildChat needle, prompt, response, row, or preview was found. I did not print or load raw corpus text.

**The reported `model_small` failure**

At the actual reviewed head, `docs/FINDINGS.md:5446` already calls the unexplained failure **OPEN**, excludes it as a valid catch of bug 1, and says the message was not kept. It does not establish that the failure was random or harmless. `results/schema13/plant.py:55–64` captures stdout/stderr but persists only failed test names. The historical panic cannot be recovered from these artifacts.

There are two distinct sources of variability on main:

- Process-global coverage counters contaminate mixed model-test runs, as finding 3 explains. This cannot, by itself, explain the original isolated `model_small` command.
- Even an isolated fixed seed is not a fixed generated history. `opts_for` gives some seeds a 20 ms commit timer (`model.rs:3724`); crash copying observes asynchronous commits (`:3745–3792`). `tear_log` returns without consuming random numbers when no nonempty WAL remains (`:3803`), but consumes them when a record exists. `crash_checks` then conditionally consumes more RNG for writes based on that outcome (`:3888–3900`), using the same generator that later creates queries (`run_case`, `:4084`). `Durability::None` crash prefixes similarly depend on which writes have committed (`:3857`). Consequently shape frequencies and some lower-bound coverage checks can vary between runs. The reference uses `BTreeMap`/`BTreeSet` (`:77`), not randomized map iteration. Temporary paths have process ID plus a per-process atomic counter (`:3690–3697`), so concurrently running seeds do not share a path; reuse after PID recycling is a separate old cleanup concern, not evidence for this event.

The isolated schema-13 `model_small` run passed. It checked 1,587 aggregate queries and 1,670 score aggregates, with every coverage assertion passing. This is one passing run, not proof that the historical error was a coverage failure. The schema-12 control result and final suite results are recorded below. Classification of the historical event remains **unresolved** unless its panic is reproduced or recovered: neither an engine defect nor a harmless flake has been established. Preserve full per-mutation test output on future runs; a rerun that passes must not erase the first failure.

**Independent execution and limits**

Every Cargo run used `SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk`, `CARGO_BUILD_JOBS=4`, `CARGO_TARGET_DIR=/tmp/review-s13-target`, `nice -n 15`, release mode, and `--test-threads=2`. The model's existing `par` helper internally starts four seed workers; it was not edited. No timing benchmark was run and elapsed test times are not performance results.

Verification results:

| Run on schema 13 | Result | Retained output |
|---|---|---|
| `--test compat` | 6 passed | `/tmp/review-s13-focused.log` |
| `--test delete` | 7 passed, including concurrent delete/purge and crash repair | `/tmp/review-s13-focused.log` |
| `--test fixtures` after correcting the control-fixture location | 5 passed, 1 deliberately ignored generator entry point | `/tmp/review-s13-focused-final.log` |
| `--test pieces` | 27 passed | `/tmp/review-s13-focused-final.log` |
| `--test scores` | 11 passed | `/tmp/review-s13-focused-final.log` |
| Isolated `--test model model_small` | 1 passed | `/tmp/review-s13-model-small.log` |
| Three independent `review_schema13` probes | 3 passed | `/tmp/review-s13-focused-final.log` |

That is **57 repository tests plus 3 independent probes** on schema 13. Separately, the **schema-12 control** ran `cargo test --release -p magpiedb --test model -- model_small model_long --test-threads=2 --nocapture`: **both passed**, exit 0, in `/tmp/review-s13-main-model.log`. Thus the original panic was **not reproduced**. The ignored merge tool also returned success on the old fixture, which is the demonstrated compatibility bypass, not a passing compatibility test. The separate term-behavior probe was repeated against the v13 fixture to retain its exact error/count output.

The first fixture hash test failed only because my extracted v12 control fixtures were temporarily under `testdata/stores`; its exact-file-set check correctly rejected the extra directories. I moved them to scratch-only `legacy-fixtures` and reran the affected fixture suite. No checked-in fixture bytes were changed. My added probe initially had two Rust type errors, corrected before execution; neither was a product failure.

The schema-12 model control was built in this same scratch worktree by restoring `crates/core/src/span.rs` verbatim from `5feeb1e`. All other production core code is identical between the two commits; `door.rs` changes only its `#[cfg(test)]` version assertion. `model.rs` is byte-identical. After compilation the schema-13 source was restored. No test was run in the user's main checkout.

Useful reproduction commands (inside a fresh detached review checkout; use a private target directory and the environment above):

```sh
nice -n 15 cargo test --release -p magpiedb --test pieces --test compat --test fixtures --test scores --test delete -- --test-threads=2
nice -n 15 cargo test --release -p magpiedb --test model model_small -- --test-threads=2 --nocapture
# Copy /tmp/review-s13-probes.rs into crates/core/tests/review_schema13.rs.
# Extract base v12-clean and v12-damaged into scratch legacy-fixtures/, outside testdata/stores/.
nice -n 15 cargo test --release -p magpiedb --test review_schema13 -- --test-threads=2 --nocapture
# A disposable copy only; this command demonstrates the pre-existing tool bypass:
DISK_STORE=<copy-of-base-v12-clean> nice -n 15 cargo test --release -p magpiedb --lib disk::merge_one -- --ignored --exact --test-threads=2 --nocapture
nice -n 15 python3 /tmp/review-s13-audit.py <review-checkout>
```

Not independently run: full core suite, full pieces-default suite, server executable/API suite, Node/Python suites, MinIO/S3 integration, all planted mutations, fresh real-data ingestion, reverse refusal using a separately built schema-12 server/bench binary, and timed benchmarks. Those limits do not turn the checked-in results into independent proof. There is no remaining identified reader of the removed term indexes within the reviewed product.

Cleanup verified: `/tmp/review-s13` was removed with `git worktree remove --force`; `/tmp/review-s13-target` was removed. The main checkout is clean. The report, probe source, audit script, hashes, and logs named above remain in `/tmp` for review.

**10-line summary**
1. MERGE: no blocker or major production regression found.
2. Both removed term indexes have no remaining Magpie query/delete reader.
3. Stored parent IDs and root-ID columns preserve reads, joins, and summaries.
4. Adversarial attribute-name, root, score, delete, and purge checks are covered.
5. Core schema-12 refusal preserves bytes; normal S3 paths are source-checked.
6. Minor existing gap: `disk::merge_one` rewrites schema-12 stores without the door.
7. Minor new documentation error: term queries error or scan, not always return zero.
8. F80 arithmetic, 152 ledger checks, fixture answers/hashes, and privacy checks agree.
9. Model coverage can vary; the discarded historical panic remains unclassified.
10. Main checkout untouched; full evidence and validation limits are in this report.
