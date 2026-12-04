# Disk step I: every reader of a span id or a trace id

**Status: an inventory, made by a search and read by hand. Nothing here is built.** Date: 2026-12-04. Ticket ANU-72 (disk). Base: `main` at `11836ff`. It is the list of the design (`~/magpie-work-notes/2026-12-04/magpie-disk-steps-design.md`, section 8), with the lines of today's `main` and of the three gate branches.

## In plain words

Today the store finds the documents of a trace id or a span id in a word list (`trace_id`, `span_id`, and `tr_id` for the trace summaries). Disk step I takes these three word lists away and finds the documents through the id column and a small map file (`<segment>.ids`, `docs/disk/i-decisions.md`). Tantivy does not do that by itself: a term query of a field with no word list scans the whole column, or is an error (`crates/core/docs/agent-queries.md`, schema 12). So EVERY place that asks a word list for an id must change in the same commit. This file is the list of those places.

45 places read an id. 34 are on `main` (12 in queries, 10 in the writer's reads, 10 in deletes, 2 in tools); 11 more come with the fast search of gates 4, 4c and 5.

## What a reader needs

Each place needs one or more of these from the new look-up. The letters are in the table.

| letter | the need | today | with the map |
|---|---|---|---|
| **L** | the alive documents of ONE id, in order | a `TermQuery`, or the word list read by hand (`terms().get`, `read_postings_from_terminfo`, then `is_deleted`) | the id -> its ordinal (the column's dictionary) -> `Field::live(ordinal, alive bits)` |
| **P** | the alive documents with a trace id AND a span id | two word lists and `seek` (`find_copies`), or a `BooleanQuery` of two term queries | two lists of the map, `List::seek` on each |
| **S** | the documents of MANY ids | a `TermSetQuery` | a union of lists, each document once, under the budget of the call. A `TermSetQuery` of a field with no word list is an error |
| **D** | a delete by id that Tantivy applies by operation number (also to documents added before it in the same commit) | `delete_term`, or `delete_query` of term queries | `delete_query` of a query of our own, whose weight needs no searcher. Never a list of addresses found before |
| **F** | how many documents an id has in a segment, deleted ones too, with no read of its list | `TermInfo::doc_freq` | `Field::count(ordinal)`: one read of the count stream |
| **E** | is the id in the segment | `terms().get(id).is_some()` | `dictionary.term_ord(id).is_some()` of the column |
| **+T** | only trace summaries (`doc_type` 1) | the field `tr_id`, which only summaries have | the list of `trace_id` AND `doc_type` = 1. Without it a look-up also finds the scores of the trace |
| **+score**, **+time** | another condition of the same query (scores only; a time range) | a second clause | the same clause, kept |
| column | the id of a document that is already found | the string column | no change. Share the open column with the map's look-ups (design, D302) |

"spans": the span index. "traces": the traces index (summaries, scores, rows).

## The places

<!-- lines:begin -->
Refs: main = `origin/main` at `512b16c`, G4 = `origin/t3/pieces-fast-search` at `a0d253e`, G4c = `origin/t3/gate-4c` at `c3e9281`, G5 = `origin/t3/gate-5` at `733a698`. Made by `python3 results/disk-i/readers.py`; do not edit the table by hand.

| # | file | the call | needs | main | G4 | G4c | G5 | case |
|---|---|---|---|---|---|---|---|---|
| 1 | `query.rs` | `Store::get_trace` | L spans | 832 | 832 | 832 | 832 | get_trace |
| 2 | `query.rs` | `Store::get_scores` | L traces +score | 894 | 894 | 894 | 894 | get_scores |
| 3 | `query.rs` | `plan_filter`: `TraceFilter::trace_id` | L traces +T | 978 | 980 | 980 | 980 | find_traces_by_id |
| 4 | `query.rs` | `in_ids`: the summaries of the traces that a span join found | S traces +T | 1167 | 1169 | 1169 | 1169 | any_span_join |
| 5 | `query.rs` | `summary_addrs`: the place of the summary of each trace (for `find_sessions`, `session.rs`, and a tool, 34) | L traces +T | 1255 | 1257 | 1257 | 1257 | session_previews |
| 6 | `query.rs` | `build`: `Filter::trace_id` of a span query (search, count, aggregate); on the gates also a KEY of the fast path | L spans (+F as a key) | 1458 | 1481 | 1481 | 1481 | search_by_trace |
| 7 | `query.rs` | `find_copies`: the span documents of (trace, span) for a preview and for the commit's read of an old source | P spans | 1908 | 1945 | 1945 | 1945 | long_preview |
| 8 | `export.rs` | `Store::trace_spans` | L spans | 227 | 227 | 227 | 227 | trace_spans |
| 9 | `export.rs` | `Store::get_span` | P spans | 260 | 260 | 260 | 260 | get_span |
| 10 | `score_agg.rs` | sums of scores joined to their traces: the summaries of the scored traces | S traces +T | 660 | 660 | 660 | 660 | score_sums_by_trace |
| 11 | `score_agg.rs` | sums of scores by an attribute of the root span: the traces | S spans (with 12) | 685 | 685 | 685 | 685 | score_sums_by_root |
| 12 | `score_agg.rs` | the same: the root span ids (a set of trace ids AND a set of span ids) | S spans | 686 | 686 | 686 | 686 | score_sums_by_root |
| 13 | `trace.rs` | `committed_facts`: the facts of the stored spans of a trace that gets a write | L spans | 911 | 911 | 796 | 796 | write_to_stored_trace |
| 14 | `trace.rs` | `trace_nums`: the number of a trace, from its summary (`tr_id`) or its spans (`trace_id`) | L traces +T / L spans | 939 | 939 | 824 | 824 | write_to_stored_trace |
| 15 | `store.rs` | the caller of 14 with `tr_id` | L traces +T | 1402 | 1573 | 1540 | 1518 | write_to_stored_trace |
| 16 | `store.rs` | the caller of 14 with `trace_id` (spans with no summary after a crash) | L spans | 1406 | 1577 | 1544 | 1522 | (crash test) |
| 17 | `store.rs` | `rebuild`: the stored spans of a trace in an hour (pieces) | L spans +time | 2053 | 2224 | 2156 | 2134 | (pieces tests) |
| 18 | `store.rs` | `row2`: the stored copies of (trace, span) before an upsert with pieces | P spans | 1961, 1962 | 2132, 2133 | 2064, 2065 | 2042, 2043 | (pieces tests) |
| 19 | `store.rs` | `scores_now`: every score of the touched traces | S traces +score | 2336 | 2507 | 2439 | 2417 | scores_survive_summary |
| 20 | `load.rs` | `each_live`: the load of a trace that is not in the cache (pieces) | L spans | 160 | 160 | not in this branch | not in this branch | (pieces tests) |
| 21 | `load.rs` | `load`: which segments have the trace | E spans | 180 | 180 | not in this branch | not in this branch | (pieces tests) |
| 22 | `owners.rs` | the owners of the pieces of a trace in an hour | L spans +time | 466 | 466 | 466 | 466 | (pieces tests) |
| 23 | `store.rs` | `upsert`: delete the old version of (trace, span) | D spans, P | 1567, 1568 | 1738, 1739 | 1697, 1698 | 1675, 1676 | upsert |
| 24 | `store.rs` | `Prepared::DeleteTrace`: every span of the trace | D spans, L | 1735 | 1906 | 1865 | 1843 | delete_trace |
| 25 | `store.rs` | `Prepared::DeleteTrace`: the summary AND the scores of the trace | D traces, L (all types) | 1736 | 1907 | 1866 | 1844 | delete_trace |
| 26 | `store.rs` | `rebuild`: delete the spans of a trace in an hour | D spans, L +time | 2081 | 2252 | 2184 | 2162 | (pieces tests) |
| 27 | `store.rs` | `drop_inner`: the scores of the traces that a drop takes | D traces, S (all types) | 2244 | 2415 | 2347 | 2325 | drop_before |
| 28 | `store.rs` | the commit: delete the old summary of a trace. NEVER its scores | D traces, L +T | 2395 | 2566 | 2498 | 2476 | scores_survive_summary |
| 29 | `store/delete.rs` | `delete_traces(TraceIds)`: the summaries of the listed traces | S traces +T | 247 | 247 | 247 | 247 | delete_traces_by_id |
| 30 | `store/delete.rs` | the same: the scores of the listed traces, also of a trace with no span | D traces, S +score | 289 | 289 | 289 | 289 | delete_traces_by_id |
| 31 | `store/delete.rs` | a delete by user, session or filter: the scores of the found traces | D traces, S +score | 325 | 325 | 325 | 325 | delete_traces_by_user |
| 32 | `store/delete.rs` | `delete_scores`: the query of 30 and 31 (also by `sc_session`: stays native) | D traces, S +score | 374 | 374 | 374 | 374 | delete_traces_by_user |
| 33 | `disk.rs` | a tool of the bench (`internals`): one span by its ids | P spans | 952 | 952 | 952 | 952 | get_span |
| 34 | `disk.rs` | a tool of the bench: the summaries of some traces, through 5 | L traces +T | 959 | 959 | 959 | 959 | session_previews |
| 35 | `narrow.rs` | the key start: one LOOK for each key (a trace id is one of the keys) | E + F | not in this branch | 192 | 180 | 171 | (gate tests) |
| 36 | `narrow.rs` | the choice: the key with the shortest list | F | not in this branch | 197 | 185 | 176 | (gate tests) |
| 37 | `narrow.rs` | the candidates: a WALK of the shortest key's list | L spans | not in this branch | 226 | 263 | 204 | (gate tests) |
| 38 | `narrow.rs` | the other keys: a cursor on the list of each key, then a SEEK to each candidate | L spans with seek | not in this branch | 231, 236 | 308, 313 | 209, 214 | (gate tests) |
| 39 | `narrow.rs` | the trace id of a candidate: the text of a trace key, or the column | column | not in this branch | 265 | 340 | 243 | (gate tests) |
| 40 | `narrow.rs` | the trace id column, opened once for a call (D302 on 4c) | column (share it) | not in this branch | 435 | 509 | 396 | (gate tests) |
| 41 | `fast.rs` | the owners of a trace: the documents of the trace in a segment | L spans + F (fuel) | not in this branch | 1547 | 1520 | 1494 | (gate tests) |
| 42 | `fast.rs` | the trace id of a document, from the column | column | not in this branch | 1315 | 1301 | 1275 | (gate tests) |
| 43 | `prim.rs` | the primitive WALK: takes a word list and a term info | L (new: a key list) | not in this branch | 411 | 398 | 389 | (gate tests) |
| 44 | `prim.rs` | the primitive cursor SEEK, for words and for keys: a key of a map needs a kind of its own | L with seek | not in this branch | 382 | 378 | 369 | (gate tests) |
| 45 | `query.rs` | the keys of a fast search: every exact field of the filter, the trace id too | E + F | - | 1493 | 1493 | 1493 | (gate tests) |
<!-- lines:end -->

`G4c` and `G5` start from a `main` before gate 3d (`36b4888`): `load.rs` is not in them. It comes with their rebase.

### What is not in the table

- **Writers and stored values.** `trace_doc`, `to_doc` and the score writer put the id into a document; `from_doc`, `id_of`, the scan and the export read the stored value or the column of a document that they already have. They do not look anything up. The search of `readers.py` knows them by pattern (`NOT_A_LOOKUP`).
- **Keys that are not ids.** `user_id`, `session_id`, `sc_key`, `sc_session`, `ss_id`, `ru_key`, `tr_facts`, `tr_session`, `r_piece` keep their word lists. The key list of the gates (sites 35 to 45) therefore has two kinds: a word list (`user_id`) and a map (`trace_id`). The design calls the common type a key list (`physical_doc_freq`, `advance`, `seek`).
- **Word and phrase readers** (`contains.rs`, `scan.rs`, the gates' word cursors). Step I does not touch them.

### Outside `crates/core/src`

Searched on `main` (`git grep -nE 'inverted_index\(|Term::from_field_text|TermSetQuery|delete_term|"tr_id"'` over `crates/core/tests`, `crates/server`, `crates/s3`, `stress`, `bench`, `bindings`):

| where | what it does | at the cutover |
|---|---|---|
| `crates/core/tests/delete.rs:301`, used at 375, 396, 507, 636, 781 (`segments_with_term`) | after a purge, no segment may have the deleted trace id in the word list of `trace_id` or `tr_id` (the bytes left the disk) | ask the dictionary of the column instead, and that no map lists the documents. The raw search of the files stays |
| `crates/core/tests/pieces.rs:690` (`schema13_keeps_no_terms_of_parent_and_root_ids`) | says that `tr_id` HAS terms (3) | turn it over: `tr_id`, `trace_id`, `span_id` have no terms, the two columns are there, each segment has an `.ids` file |
| `crates/core/tests/mask.rs:354`, `tests/pieces.rs` (the other hits), `tests/real_reads.rs` | word lists of text fields and of `r_piece` | no change |
| `crates/core/tests/shared/invariants.rs` | reads spans through `testing::pieces_of`: no word list of an id | no change. Keep it independent of the new look-up |
| `crates/core/tests/model.rs`, `stress/src/main.rs` | compare the public answers with a model in memory: no index read | no change. They are the reference: never route them through the map |
| `bench/tantivy`, `bench/tantivy-deep`, `bench/magpie/src/pieces/*` | indexes of their own (a rival, and old prototypes), not a store | no change |
| `crates/server`, `crates/s3`, `bindings` | no hit: they call the public API | no code change. S3 must carry the `.ids` files (`docs/disk/i-integration.md`) |

## Expected answers

`testdata/id-lookups/cases.json` has a small store of made-up spans and scores and, for each public call that reaches a place of the table, the answer it must give. `crates/core/tests/idmap_cases.rs` runs it against the store of today (the word lists). The same file, unchanged, is the acceptance test of the cutover. The column "case" of the table names the case. "(pieces tests)", "(gate tests)" and "(crash test)": no public call reaches the place alone; the suites of that part cover it (`tests/pieces.rs`, `tests/pointers.rs`, the model test with pieces on, the gates' own tests, `magpie-stress crash`).

## Where the column and the word list do not hold the same ids

The map finds what the COLUMN holds. Measured in Tantivy 0.27.0 by `where_the_column_and_the_word_list_differ` (`crates/core/tests/idmap.rs`):

| id | word list | column | today | with the map |
|---|---|---|---|---|
| at most 65,530 bytes (`MAX_TOKEN_LEN`) | yes | yes | found | found |
| more than 65,530 bytes | **no** (Tantivy drops the term and logs a warning) | yes | the span is stored and counted, and `get_trace` of its id finds nothing | it would be found |
| empty | yes | yes | the store refuses an empty id (`Span::rules`), so no store has one | the same |

The store has no limit for the length of an id. An id of more than 65,530 bytes is an input that no real client sends: by the rule of 2026-12-02 it goes on the list of ANU-81, with this limit line. The decision for the cutover is OPEN (`docs/disk/i-decisions.md`, D-I-14): keep "not found" on purpose, or refuse such an id at the write.

## Keep it true

```sh
python3 results/disk-i/readers.py           # writes the table above and results/disk-i/readers.json
python3 results/disk-i/readers.py --check   # exit 1: a place is gone from every branch, or a line with an id field is in no place
```

Run it after a rebase of a gate branch and before the cutover. The check is a search for the names of the three fields and for `key.field()`. A reader that takes the field another way (a field found by its name at run time) is not seen by it: the design asks for a second search by `TermQuery`, `TermSetQuery`, `delete_term` and `inverted_index` at the cutover, and for a test that fails when one reader is left unchanged.
