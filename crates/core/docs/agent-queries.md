# Queries: filters, lists, sums, scores, text search

Read the root `AGENTS.md` and `crates/core/AGENTS.md` first.

## Query structs and JSON

- serde reads a struct from a JSON list by position: `"not": []` is the empty filter, so it matches nothing. This holds for every query struct.
- `SearchQuery`, `TraceQuery` and `SessionQuery` have a `Default` written by hand with `limit: DEFAULT_LIMIT` (50), the same as the JSON default (ANU-93, D384; before, `..Default::default()` gave `limit: 0`, no rows). `tests/defaults.rs` checks it. A new list query gets the same `Default`, never a derived one.
- See `crates/core/AGENTS.md`: JSON shape of query types.

## Filters and trace queries

- A filter is a tree (D38): `and`, `or`, `not` in `Filter` and `TraceFilter`. `or: Some(vec![])` matches nothing; `None` is not set. If you add a field to `Filter`, also add it to `sums_answer` and `summary_fact` in `query.rs`, to the reference `matches` in `tests/model.rs`, and to the `.d.ts` and `.pyi`.
- In a span condition of a trace query, only `or` alone can use the saved facts (one per branch). `and` and `not` must hold on ONE span: they are a join. "A span that is not a tool call" is not "no tool call"; the second is `filter.not.anySpan`.
- A range of a trace total always has a lower end (`total_range`): Tantivy reads a range with no end at all as "every document", which would match traces with no duration and documents that are not summaries.
- Every query that `resolve` builds for the traces index must match summaries only. `not` takes from `of_type(DOC_TRACE)`, never from `AllQuery`: that index also has scores, saved-sum rows, session rows and the commit record.
- `root` in a trace query is the span that the summary names, not "a span with no parent". `root_join` needs id strings only for traces that do not have exactly one span with no parent.
- The saved sums answer a filter tree only when every filter in it has `kind` and `model` only, with a time range at most at the top. A saved row has no time, so a time range lower in the tree must read the spans.
- Schema 12 (D210, F72): the fields `started_at`, `tr_started_at`, `ss_started_at`, `ru_hour` and `sc_value` have a column and NO terms. Every query of them is a `RangeQuery` (`time_range`; the score range in `score_query`; the saved rows in `rollup_query` and `rollup::from_spans`; the drop, the delete of old saved rows and sessions, and the delete of a rebuilt hour in `store.rs`), and Tantivy answers a range on a fast field from the column, with or without terms. A field with NO terms behaves three ways in Tantivy 0.27 (review of schema 13, `results/schema13/review-term-behavior.log` on the `v13-clean` fixture; the probe is in `results/schema13/review.md`): a `TermQuery` with scores off on a FAST field becomes a range of one value over the whole column (`term_query.rs` `weight`, about line 126: it FINDS documents, by a scan of the column, slower than a word list); a `TermQuery` with scores on, or on a field that is not FAST, is an error `SchemaError("Field ... is not indexed.")` (`specialized_weight`, about line 96); a `TermSetQuery` is that error too (`set_query.rs`, about line 42); a walk of the word list (`SegmentReader::inverted_index`) gives an empty list and no error. So never write a term query for such a field: give it a range of one value, or give the field terms back in a new schema. The `INDEXED` flag is gone from the schema: a number or bool field that a term query reads (`doc_type`, `is_root`, `has_error`, `tr_has_error`) is `NumericOptions::default().set_indexed()`, with no fieldnorms. Test: `schema12_keeps_no_fieldnorms_and_no_terms_of_range_fields` (`tests/pieces.rs`) reads the segment files of both indexes.
- No search scores, so no field has fieldnorms (schema 12). Every search runs with scoring off: `Count`, `DocSetCollector` and the collectors of the crate (`requires_scoring` is false: `query.rs`, `rollup.rs`, `score_agg.rs`), `EnableScoring::disabled_*` where a weight is made by hand, and a delete query (Tantivy makes its weight with scoring off). With scoring off Tantivy reads no fieldnorm (`TermWeight::fieldnorm_reader`, `PhraseWeight::fieldnorm_reader`: a constant). A collector that scores (an order by relevance) needs fieldnorms back: a new schema.
- Attribute keys are split at dots (`expand_dots`): OTel's flat `gen_ai.tool.name` and a nested `{"gen_ai": {"tool": {"name": ..}}}` both match the path `gen_ai.tool.name`.

## Step search (ANU-109, D377 to D384)

- The code is `src/steps.rs`; `query.rs` only calls it (`find_traces`: `Pattern::new`, `plan_steps`, `check_steps`, `Found::attach`). `steps` is a field of `TraceQuery` only, never of `TraceFilter` (D382: `or`/`not` would need the check of every trace, a delete by filter is a write-log record of JSON, and the sums do not need it).
- How it runs: the plain steps and the `count` steps with a `min` of 1 or more become `anySpan` conditions (`plan_spans`), so the indexes find the candidate traces. Then each candidate trace is read (the spans of each step, sorted by start, span id and the `same` values; the parents only when a tree relation is asked) and checked by a walk with a memo (`Walk`). The memo key is the step and the rows taken by the steps that later steps name; a dead end is kept only when no step outside that key blocked a row (the rule "two plain steps take two spans").
- The rules are in two places: `src/steps.rs` and the brute-force `reference` of `tests/steps.rs` (`model_random_small_traces`). Change them together.
- Bounds (`StepLimits::DEFAULT`): 50,000 candidate traces, 200,000 rows of the steps, 200,000 spans read for the parents, 20,000,000 units of work. Over one: an `InvalidQuery` that says how to narrow, never a part of the answer. Tests set small bounds with `internals::with_step_limits` (thread-local). The bounds are design limits: their time was not measured (F114).
- The server shows an `InvalidQuery` message only when `crates/server/src/redact.rs` knows its shape: each `steps: ...` message has its start there (a name of a step and a count are cut; the bounds come from `StepLimits::DEFAULT`, unit test `step_messages_name_the_bounds_of_the_engine`). A new or changed `steps:` message changes `redact.rs` in the same change; `crates/server/tests/steps.rs` sends every wrong step and every bound. MCP: `find_traces` lists `steps` (`step_schema` in `mcp.rs`, checked against the fields of `Step`), and `stepSpans` is in `WHOLE` (span ids are never cut).
- `parent_span_id` is stored only (schema 13): the walk reads it with a `DocumentDeserialize` that stops at that field (`ParentId`), as the export does.
- Copies of one span id (D140) are one span: `count` counts span ids, and the parents of a span are those of all its copies.

## Run diff (ANU-110, R-NEW-1 to R-NEW-5)

- The code is `src/diff.rs`; the rules are at its top. The same rules are written for users in `crates/server/README.md` (`POST /v1/traces/diff`) and `docs-site/queries/diff.mdx`: change the three together. Tests: `tests/diff.rs` (one test per rule, and the bounds), the unit tests of `diff.rs` (the loose hash, the name, the subsequence), the server's `tests/diff.rs` (OTLP in, the route, keys, the MCP size) and the shared examples (`diffTraces`).
- The work is bounded per run: `maxSteps` spans (at most `MAX_DIFF_STEPS`), at most `MAX_DIFF_TEXT_BYTES` of text read (tests set a small bound with `internals::with_diff_text_bytes`, thread-local: call the diff on the test thread), and the walk and the alignment are loops, never recursion (a chain of 2,000 nested spans must run on a 256 KiB stack). The table of the subsequence is `u32`, one per pair of steps of one level.
- `firstDifference` has two modes (`same_input`): with the same first input every difference counts in event order; with other inputs, three rounds (`round`: what the runs did, then numbers, then texts). `runs_with_other_inputs_differ_first_in_what_they_did` and the planted bug "one round" hold it; `tests/mcp_ask.rs` (`why_did_this_run_fail_finds_the_failed_step`) caught the one-round rule on the demo runs.
- The server shows a `diff: ...` message whole only because `crates/server/redact.rs` lists each one (`FIXED`, `FIXED_START`; unit test `diff_messages_are_shown_whole`), and `api.rs` turns `diff: trace a|b not found` into a `404` by its start. A new or changed message changes both.

## Text search and the tokenizer

- A text query names its fields once, in the loop of `Store::build`. A second place that named `input` and `output` made `contains` on `errorText` search the input (F39).
- The text conditions go LAST in the AND of `Store::build` (D181): Tantivy then asks no text query for a segment that another condition rules out. Keep them last when you add a condition.
- JSON text in `input`/`output` is fine: a word right after a JSON escape (`\nRefund`) is indexed as written and without the escape letter, at the same position.
- The tokenizer (`tokenizer.rs`, D37) has three kinds of characters: Han and kana (one word each), pair scripts (`is_pair`: Thai, Lao, Khmer, Burmese, Korean syllables; pairs of characters that overlap), and all others (runs of letters, digits and the marks after them). `tests/model.rs` has a copy of the rules; `bench/real/convert.mjs` has a short copy for its needles (Latin words between spaces). Change them together, and bump `SCHEMA_VERSION`.
- A words query is split at white space, and each part is a phrase of its own (D39): `e-mail` is `e` next to `mail`, a run of Thai or Chinese characters is that run. The rule is in `Store::build` (`query.rs`) and in `matches` of `tests/model.rs`: change them together.
- `char::is_alphanumeric` is false for 1,163 of the 2,543 combining marks of Unicode 17 (Thai tone marks, the Indic virama). Never use it alone to find the end of a word. `MARKS` in `tokenizer.rs` holds the rest; `UNICODE_DATA=<UnicodeData.txt> cargo test --release -p magpiedb --lib marks_table -- --ignored` checks the table.
- A test word for a script without spaces must come from inside a run of text. A word between two spaces passes with a broken tokenizer (it happened in `query-examples.json`).
- `contains` and `prefix` (`contains.rs`, D48) are Tantivy's `RegexQuery` (one piece) and `RegexPhraseQuery` (several) on patterns made from the tokenizer's words. They walk the term dictionary of every segment: the cost is per segment. Do not add an n-gram field for this without a new decision.
- Several pieces may match at most 16,384 words per segment (`MAX_WORDS`). The error comes from Tantivy while the query runs; `From<TantivyError>` in `lib.rs` maps it to `InvalidQuery` by the start of its message. If the Tantivy version changes, the test `inside_a_word_limit` must still pass.
- On a segment with pieces the limit is counted by `expand::walk` on own words and W (D320 to D324; `crates/core/docs/agent-pieces.md`): if the Tantivy version changes, it must still count as `regex_phrase_weight.rs` does (`tests/limit.rs`).
- The rule of `contains` is in `contains::query` and in `phrase_in` of `tests/model.rs`: change them together.

## Lists, cursors, previews, reads

- Lists page by cursor (D32): `search_query`, `find_traces` and `find_sessions` share `count_and_page` and `TopByTime` in `query.rs`. A cursor is the sort key of the last row, not a snapshot. `testdata/query-examples.json` holds cursor strings as text: a change of the cursor encoding (`Pos`) changes that file. Span ties sort by span id, then trace id.
- The list collector (`TopByTimeSeg::collect`) must reject a document on its time before it reads an id column: almost every match loses on time alone. Reading the ids first cost 20% of the newest-spans list and the mix (F27).
- Lists sorted by time (`top_by_time` in `query.rs`) visit segments from the best time on and stop early (D36). They trust the time range in each segment's column header, and they skip a segment whose time column is empty: every span, summary and session row must carry its time field.
- Previews of a trace (trace lists and session rows) come from the trace summary (D71): the first 200 characters (`KEPT_PREVIEW_CHARS`) of the input and the output. The rule that picks the span is in `trace::Running` only; the copies are `text_sources` in `tests/model.rs`, `expect_texts` in `stress/src/main.rs`, and `sources` in `tests/previews.rs`. Change them together, then plant the bugs of `results/planted-bugs-anu71.jsonl` again. The benchmark's Q13 and Q23 answers (`bench/SPEC.md`) depend on it.
- `testing::PREVIEW_READS` is per thread: call the list on the test thread.
- The read calls `trace_spans`, `get_span`, `export` and `export_scores` are in `crates/core/src/export.rs` (D44, D45). A stored span has its fields in `to_doc` order: the reader of the parent id (`ParentOf`) needs the parent id before the texts.
- `n / 1e9` does not always load back as `n` nano-dollars above 2^51: the export writes the number that does.
- Copies (D140 to D144, F66): `write` stores a span id twice, and the copies can differ. Every answer that takes ONE copy takes the least by the copy order: `trace::fact_cmp` (the fact part), then `trace::kept_texts`, then the line of `export` (`export::least_copy`). Never "the one that came first" or "the first in the index": a merge, a purge, a rewrite of an hour or a reopen with an empty cache changes that order. The places: the summary's picks (`Running::summary`, only for a pick whose `Least` counted more than one span: `tie`), the commit's read of an old source (`query::Of::One` names the copy by start, root flag and end; `Of::Tied` reads every copy with that start), the long preview (`Of::Starts`: the first live copy if it starts with the kept preview, else every copy; none is an error), `get_span`, `get_trace`. A store with no copies does none of this work: `a_store_with_no_copies_reads_what_it_read` (`tests/copies.rs`) counts it, and `testing::COPY_TIES` must stay 0 there.
- A new field of `SpanFact` that a summary reads goes into `fact_cmp` too, with the same value from `SpanFact::of` and from `FactColumns::fact` (or the writer and a reader of the index take different copies). `tags` are not in it: the two give them in another order.
- Lists of rows (`trace_spans`, `search_query`) give every copy; copies with one key come by the copy order of their stored values (`TopByTime::finish`, `export::order_copies`), NEVER by their places in the index: a background merge moves the documents with no new commit, a read-only store adopts it at `refresh`, and a cursor skips a count of copies (D143, the review of gate T: an order by place gave one copy twice and skipped the other). A segment keeps every copy of its worst row as a candidate (`TopByTimeSeg::ties`), so the copies of a key at the cut are all there. A key with one row does no copy-order work. The model checks such rows exactly, also in its cursor walk with writes. `export` gives copies with one start in no promised order (D144).
- The reference copies of the copy order: `copy_cmp` in `tests/model.rs`, `stress/src/main.rs` and `tests/previews.rs`, the package READMEs ("copies"). Change them together, then plant the bugs of `results/planted-bugs-gate-t.jsonl` again (`results/gate-t/plant.py`). The model's root filter and root attributes mirror the store's rule for copies (`root_matches`, `trace_keys`): a copy of the root span id that meets the filter (of the earliest that do), every copy's attributes.

## Aggregates

- `Store::aggregate_query(&AggregateQuery)` runs percentiles, sort and limit. The old 3-argument `aggregate` ignores them: every package must call `aggregate_query` (the Python package once did not; the shared examples caught it).
- Percentile `p` is kept in ten-thousandths of a percent and ranks are integer math: never compute ranks in floats (99.9 x 1000 / 100 lands above 999). With many small groups (group by trace) the sketch uses more memory than exact.
- `thenBy` in an aggregate works only with a time bucket in `groupBy` (D43). `sort` and `limit` then rank the series, not the rows. The rule is in `aggregate_query` and in `State::series` of `tests/model.rs`: change them together.
- A group by attribute has no column. The collector only marks the matching spans; `GroupSumSeg::by_attribute` makes the groups at the end of a segment from the terms of the path. The tags column has many values per span: `SegKey::each` gives every value once.
- A new `GroupBy` or `StrField` variant also goes into `rollup_plan`, `group_keys` in `tests/model.rs`, the `.d.ts`, the `.pyi` and the three READMEs. A sum that does not fit 64 bits is an error also in a row that `limit` cuts.
- `cargo test --release -p magpiedb --test model model_small -- --nocapture` prints how often each aggregate shape was checked; the test fails when a shape is below 1%.
- `model_small` run with only one or two other model tests can fail its 1% shape rule: run it alone or with the whole file.

## Usage and costs

- `inputTokens` and `outputTokens` hold their parts (D49). Never add `cacheReadTokens`, `cacheWriteTokens` or `reasoningTokens` to a total.
- The usage columns of a span are written only when the value is above 0 (the time and the costs: when set). A percentile of the three token parts takes "no value" as 0 (`Metric::none_is_zero`); a time or a cost never.
- The cost is settled in `Store::add` before the log record (`Span::settle_cost`, D51). Replay never computes a cost.
- A saved-sum row has 10 sums (`rollup::values`). A new sum goes into `values`, `SPAN_COLS`, `f::RU_MORE` and `Metric::saved`.
- The reference copies of the usage rules: `settle_cost` and `summarize` in `tests/model.rs`, `expect_ref` and `usage` in `stress/src/main.rs`.
- In answers, the usage fields are left out when 0 or not set: clients read them with a default.

## Scores

- A score on a session has no `trace_id` field. A segment of the traces index can have no trace id column: never `expect` it.
- A new `Score` field goes into `normalized`, `score_to_doc`, `score_from_doc`, the key (if it tells two scores apart), `score_key` in `tests/model.rs`, `Op::Scores` in `stress/src/main.rs`, the `.d.ts`, the `.pyi`.
- `write_scores` normalizes before the log record: a record never holds a NaN.
- Sums of scores (D57, D58): the rule is in `score_agg.rs` and in `State::score_groups` of `tests/model.rs`. Change them together. The trace side is a join at query time: never copy trace fields onto a score.
- See `crates/core/docs/agent-storage.md`: the cascade of session scores.
