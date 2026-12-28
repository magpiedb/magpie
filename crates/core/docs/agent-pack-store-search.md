# The search of a store with packs (ANU-157, gate 6b)

Read `pack-design.md` first: sections 4, 7, 8, 9 and 13. Then `agent-pack-docs.md` (packs in a store, gate 3) and
`agent-pack-search.md` (the search inside packs, gate 6a). This page has the facts of the code of gate 6b, its
decisions, and at its end the report.

Packs exist only in a build with the feature `test-next-format`. No public option makes a pack.

## What is built

In a store with packs, a filter with a condition on `text` now finds packed spans. Every caller that decides
something by such a filter gives the answer of the control: the same writes into a store with no packs.

| file | what |
|---|---|
| `src/packs/ask.rs` | the glue between a snapshot and `pack/search.rs`: `At`, `PackRows`, the three things that the search asks of the documents |
| `src/query.rs` | `Store::build` takes the snapshot and joins the two answers; `build_live` is the query of before |
| `src/store/delete.rs` | the delete by a filter builds its filter for the packs of its commit (finding L1) |
| `tests/pack_store_search.rs` | the tests of this page |
| `tests/pack_store_search_l1.rs` | the test of the reviewer for finding L1, and the same delete at a replay |

**Not here:** the work limit (8.4), the memory account (8.6), lists that stop early over packs, change (b) of 8.7.
They are gate 7.

## How a filter is answered

1. `Store::build(at, filter)` builds the query of before (`build_live`). It refuses what it always refused.
2. With no pack in the snapshot, or with no `text` at any level of the filter, that query is the answer. Nothing
   else runs. A packed document has every fact of its span, so a filter of facts finds it as before.
3. Else the answer is two queries joined by `or` (`packs::joined`). No document is in both.
4. **The live part:** the query of before, cut to the documents with no `pk_row` (`packs::Unpacked`).
5. **The pack part:** `PackRows`. Its documents are the packed documents whose row meets the WHOLE filter.

### The pack part, step by step

`PackRows` asks the packs when the query starts to run (`Query::weight`), once. Then each segment only looks up
its documents.

1. **The live rows.** One pass over the columns `pk_pack` and `pk_row` of every live document of the snapshot
   (`At::live`). A row with no live document is dead. A pack with no live row is not opened and not asked.
2. **The question.** `search::Question::new(filter)`: the tree of gate 6a, with `and`, `or`, `not`, the time
   ranges and the conditions on facts.
3. **The packs.** Each pack with a live row gets `Question::rows_of`, on at most 4 threads (8 at most). Each
   thread takes the next pack.
4. **The answer** is a set of rows for each pack. A segment gives the documents whose `(pk_pack, pk_row)` is in it.

### What the search asks of the documents (`search::Rows`)

| asked | answered from |
|---|---|
| `dead(pack)` | the live rows of step 1 |
| `start(pack, row)` | the column `started_at` of the document that names the row. Read for one pack when a border of a time range cuts one of its frames |
| `fact(pack, facts)` | the query of before for that one level (`build_live`), run once on the span index. One pass answers for all packs |

**A condition on facts** is one level of the filter with no `text`, no time range and no `and`, `or`, `not`.
`errorText` is in it: the error text is in the document. `Store::pack_facts` builds the query of each such level.
It makes the same cut as `level` of `pack/search.rs`: change them together.

## The callers

Every place that makes a query from a filter calls `Store::build`. It has no default for the snapshot, so a new
caller does not compile until it gives one (D-pack-6b-2). A search of `src/` for the two text fields found one
more place: `why` (below).

| caller | public call | how it gets its snapshot | state | test |
|---|---|---|---|---|
| count | `count` | `Store::spans` | right | every test |
| lists of spans | `search`, `search_query` | `Store::spans` | right | `every_caller..`: all pages, both orders, previews |
| sums with a filter | `aggregate`, `aggregate_query` | `Store::all` (`group.rs`) | right | `every_caller..`: by kind, by hour |
| the export | `export` | `Store::spans`, now BEFORE the query is built | right | `every_caller..` |
| lists of traces | `find_traces`, `find_trace_ids` | `Store::all` (`trace_page`) | right | `every_caller..`: `anySpan`, `root`, `not`, `or`, steps |
| steps of a trace list | `steps`, `anyOf` | the `At` of its trace list (`steps.rs`) | right | `every_caller..`: two steps, a step with `none` |
| numbers of the newest traces | `internals::TraceReader` (the server) | `Store::all`, kept for its life | right | `every_caller..` |
| scores by a filter | `aggregate_scores` with `traces` | `Store::all` (`score_agg.rs`) | right | `every_caller..` |
| contracts | `check_contract`, `check_contracts`, `verify_contract` | `Store::all` (`contracts.rs`) | right | `every_caller..`: scope, step, `forEach` |
| the groups of `why` | `why_traces` | `Store::all` (`why.rs`) | right | `every_caller..` |
| the recount of `why` | `why_traces` with more runs than it reads | the same | **says that it cannot count** (below) | `why_says_what_it_could_not_count_on_every_run` |
| delete by a filter | `delete_traces`, at the call and on the writer thread | `Store::all` (`delete.rs`) | right | `a_delete_with_not_around_a_text`, `every_caller..` |
| a replay of a delete by a filter | `Store::open` | the same code (`Writer::delete_traces`): the view of the writer has the packs of its commit | right | `a_replayed_delete_with_not_around_a_text`: a log with the outcome, and one that stops before it |

**Callers that take no text condition:** `find_sessions` (`SessionFilter` has a user and a time range),
`get_session`, `diff_traces` (two trace ids), `get_trace`, `get_span`, `trace_spans`, the drop by time, `delete_user`,
`delete_session`, the saved sums (`rollup_query`: `kind` and `model` only).

**The server** has no query path of its own. A search of `crates/server/src` found only the public calls above and
`internals::TraceReader`. The server crate has no feature for the test format, so no server test ran with a pack.

**No caller refuses.** The task allowed a clear refusal for a caller that could not be made right. None was needed.

### `why`, the one caller that is not exact

- `why` reads a sample of the runs when a group has more runs than `maxRuns`. Then it counts each fact on every
  run with the index (`Recount`, `why.rs`). For a word of a text it makes its own query of ONE text field.
- A packed span has no word in a list. And the search inside packs says "the input or the output has it", not
  which of the two.
- So with packs `Recount::query` gives None for a word of `input` or `output`: "the index cannot say". The fact
  keeps the counts of the runs that were read, and `allRuns` stays false. `why` has said that for other facts
  since before packs.
- A word of `error` is counted as before: the error text is in the document.

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-6b-1 | Where do the two answers join: at each part of a text, or at the whole filter of a call? | At the whole filter | The search of 6a answers a whole tree and takes the facts and the times first (8.2, step 1). `not` is right on each side: each side answers for its own documents |
| D-pack-6b-2 | How does `build` get the packs of the right commit? | An argument `At` (the span index and its packs), with no default | Callers took a searcher and built a query in two steps. Packs of another commit would be wrong (7.1). The same choice as D-pack-3-11 |
| D-pack-6b-3 | `Words`, `Narrow` and the first exits of `Scan`: off with packs (8.1)? | They stay ON, in the live part | What they say of a packed document is thrown away by `Unpacked`. A live document has its words and pieces in live documents only (6.1, 6.3). Held by a test that sees each path run |
| D-pack-6b-4 | When are the packs asked? | When the query starts to run (`weight`), once for each query | A query is often built only to check it. The answer is kept in the query for its next run |
| D-pack-6b-5 | The recount of `why` for a word of one text field | None: the index cannot say | See above. Exact needs a search for one field, which 6a has not |
| D-pack-6b-6 | A pack fails while others are asked | Every pack is asked. The error is that of the first pack of the commit that failed | The same error in every order and every run. 6a stops at the first failure, so there the error can depend on the order |
| D-pack-6b-7 | Which threads? | Threads made for the call, 4 (`Limits::default`), at most 8 | As gate 6a. The search pool of the process is gate 7 |
| D-pack-6b-8 | Does `count` use `Question::count`? | No. It counts the joined query, as every caller | One path to prove. `Question::rows_of` gives the rows that every caller needs |
| D-pack-6b-9 | Refusals | The live part is built first, so every refusal of a filter comes with the words of before | The word limit of `contains` is met only by the live part. So a store with packs can answer where the control refuses (8.4 says so). Not tested: it needs 16,384 words |
| D-pack-6b-10 | Two live documents that name one row | An error of the search: the store is against rule I4 | Rule 5 of section 0. The pass over the columns sees it for free |
| D-pack-6b-11 | A query with a text is run on another snapshot than its own | An error, with words of its own | Its dead rows came from one snapshot. No caller does it. A guard for a later caller |
| D-pack-6b-12 | The kind of the error of a damaged pack in a search | `Error::Index` with the io error inside, and the name of the file | The answer runs inside a query of the index. Gate 3 gives `Error::Io` for a read (D-pack-3-10). The text is the same |

## Facts of the code, for whoever changes it

- **`At`** is the span index of one snapshot with the packs of the same commit. Make it from `Store::spans()` or
  `Store::all()`, never from two calls. It keeps the live rows of its packs for all conditions of one call.
- **`At::alone`** is for a store with no pack. Only the reference lists of the tests use it.
- **`build_live`** is the query of before. Called alone only where no pack can be: the conditions of the saved
  sums, the reference lists, and the test doors that walk the query tree (`testing::query`, `scan_stream::testing`).
- **A new place that reads a text field with a query of its own** (as `why` did) is wrong for packed spans. Search
  for `fs.input`, `fs.output`, `fs.w` before you add one.
- **Errors.** A refusal of a filter is `InvalidQuery`, from `build_live` or from `Question::new`, at build time.
  A lost or damaged pack is an error when the query runs. An error of the index inside a condition on facts comes
  back as the index gave it, so a refusal stays a refusal.
- **Test hooks**, for the whole process: `testing::pack_search_order(threads, order)` and
  `testing::pack_search_counts()` (`packs::SEARCH_NAMES`).

## Changes in files of other builders

| file | change | why |
|---|---|---|
| `src/packs.rs` | 5 lines: the module `ask` and its names | The glue is a child module, so it reads `Open` and `Set` |
| `src/store.rs` | the test doors `pack_search_counts`, `pack_search_order`; `testing::query` calls `build_live`; `count_on_threads` takes its snapshot first | Test hooks only |
| `src/contracts.rs`, `src/group.rs`, `src/score_agg.rs`, `src/steps.rs`, `src/why.rs`, `src/export.rs`, `src/query/trace_numbers.rs` | each takes the packs with its searcher and gives `At` to `build` or to a planner | A caller of `build` |
| `src/query/list_reference.rs`, `src/scan_stream.rs` | the references of the tests call `build_live` or give `At::alone` | They are for stores with no pack |
| `src/why.rs` | `Recount::packed` | D-pack-6b-5 |
| `tests/pack_docs.rs` | `a_text_condition_reads_no_packed_span_yet` is now `a_text_condition_finds_a_packed_span_through_its_pack` | The new truth |

`src/owners.rs`, `src/store/publish.rs`, `src/pack/` and the file format of a pack are not changed.

## Tests

`cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_store_search --test pack_store_search_l1 -- --nocapture`
prints every count below. Made-up text only. The files build only with the test format.

| test | what it holds | counts of one run |
|---|---|---|
| `every_caller_gives_the_answer_of_the_control` | The property test. Random filters, every caller of the table above, a store with packs against its control | 12 seeds: 888 filters (803 with a text, 366 with a row, 16 refused by both), 31,344 answers, 888 counts in another order, 24 deletes by a filter that took 49 traces |
| `the_shared_query_examples_have_the_answers_of_the_control` | `testdata/query-examples.json`, every example on a store with packs and on the control. Once with every span packed, once with a part of the runs | 297 examples each way, 55 with a text condition, 78 refused by both |
| `the_count_is_the_same_in_every_order_of_the_packs_and_with_1_to_8_threads` | 12 packs, one of them with no live row. Each filter with 1 to 8 threads in 3 orders | 60 filters, 1,440 counts |
| `the_fast_paths_of_the_live_part_stay_right_next_to_packed_spans` | D-pack-6b-3: flat filters with a key, once as the store chooses and once with the direct path forced. Each path is seen to run | 800 filters |
| `readers_count_the_same_while_spans_move_into_packs` | 3 readers, one of them on a read-only store, while 24 packs are published with other writes between | 13,239 answers in one run (it changes with the machine) |
| `a_pack_with_no_row_inside_is_not_read` | a time range leaves a pack out with no byte read; a pack with no live row is not asked | |
| `a_dead_row_is_never_counted` | a replaced packed span: the old text, the new text, `not` and `or` around them | 6 filters |
| `a_damaged_pack_is_an_error_and_a_delete_takes_nothing` | a changed byte in a frame: an error with the name of the file, also under `not`. The delete by a filter fails and deletes nothing | |
| `why_says_what_it_could_not_count_on_every_run` | D-pack-6b-5: each of 20 runs is the one packed run in its turn | 20 stores |
| `a_delete_with_not_around_a_text` (`pack_store_search_l1.rs`) | finding L1: the test of the reviewer, with a compare | 2 filters |
| `a_replayed_delete_with_not_around_a_text` (the same file) | the same delete applied again at an open: with its outcome in the log, and with a log that stops before it | 4 opens |
| `packs::ask::tests::a_query_with_a_text_is_refused_on_another_snapshot` (unit test) | D-pack-6b-11 | |
| `a_text_condition_finds_a_packed_span_through_its_pack` (`pack_docs.rs`) | the test of gate 3 that held a count of 0, with the new truth | |

**The steps of one seed of the property test**, with random filters after each:

1. Runs with scores. Then a first pack of some runs.
2. Replaced packed spans (the same text, another text, no text), late spans of packed runs, a deleted packed run,
   new runs.
3. A second and a third pack.
4. Three deletes by a filter with a text.
5. A merge (every second seed), then a reopen.
6. A read-only store that follows, and a last pack of everything.

**The random filters** are trees to 3 levels: `and`, `or`, `not` around levels.

- A level has a text three times in four.
- Sometimes it has `kind`, `model`, `userId`, `tag`, `name`, `hasError`, `rootOnly`, an attribute, `errorText`, a
  time range.
- Seven kinds of text: a word, two words, a phrase, a start of a word, a part inside a word, a phrase whose ends
  are parts of words, a word that no text has.

**What each filter is asked:**

- `count`, `count` on 3 search threads, `search_query` (all pages, both orders, one page with previews), two sums,
  the export, `aggregate_scores`.
- 8 forms of a trace list, each as `find_traces`, `find_trace_ids` and `TraceReader::newest`.
- For every sixth filter also 9 contract calls and `why_traces`.
- Then the count again with 1 to 8 threads in another order of the packs.

**Pieces on and off:** every third seed has pieces off, every second one cuts every text (`testing::CUT_ALL`). And
the whole file runs in the two test-format modes.

### The test of L1 was seen to fail

- The reviewer's test printed both answers. Here it compares them, with the same stores and the same two filters.
- On the base of this branch (`23cbba9b`, the code before gate 6b) it FAILED: the store with packs deleted 3
  traces, the control 1. The run is `results/pack-gate6b/l1-on-the-base.txt`.
- On this branch it passes: both delete the one trace that does not say `keep`.

## Report
