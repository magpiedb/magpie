# The search of a store with packs (ANU-157, gate 6b)

Read `pack-design.md` first: sections 4, 7, 8, 9 and 13. Then `agent-pack-docs.md` (packs in a store, gate 3) and
`agent-pack-search.md` (the search inside packs, gate 6a). This page has the facts of the code of gate 6b, its
decisions, and at its end the report.

Gate 6b was built in the test format (the feature `test-next-format`). Since the format step (gate 10) packs are in
every build, off by default: the public option `Options::pack_after` makes them.

## What is built

In a store with packs, a filter with a condition on `text` now finds packed spans. Every caller that decides
something by such a filter gives the answer of the control: the same writes into a store with no packs.

| file | what |
|---|---|
| `src/packs/ask.rs` | the glue between a snapshot and `pack/search.rs`: `At`, `PackRows`, the three things that the search asks of the documents |
| `src/query.rs` | `Store::build` takes the snapshot and joins the two answers; `build_live` is the query of before |
| `src/store/delete.rs` | the delete by a filter builds its filter for the packs of its commit (finding L1) |
| `tests/pack_store_search.rs` | the tests of this page |
| `tests/pack_delete_not_text.rs` | the test of the reviewer for finding L1, and the same delete at a replay |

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
| `fact(pack, facts, inside)` | the query of before for that one level (`build_live`), run on the documents of the pack whose rows are inside. Since gate 7 for each pack, since D-pack-int3-2 cut to `inside` |

**A condition on facts** is one level of the filter with no `text`, no time range and no `and`, `or`, `not`.
The error text is in the document, so `errorText` is such a condition too. `Store::pack_facts` builds the query of each such level.
Both take the cut from one place, `facts_of_level` of `pack/search.rs`. The error text of a level is a condition of
its own, asked after the texts (D-pack-int3-2).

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
`internals::TraceReader`. At gate 6b the server crate had no feature for the test format, so no server test ran with a pack. Since gate 9b
its S3 tests run with packs (`crates/s3/docs/agent-pack-bucket.md`).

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
| D-pack-6b-6 | A pack fails while others are asked | Every pack is asked. The error is that of the first pack of the commit that failed | The same error in every run, also when a test asks the packs in another order. `Question::count` of 6a takes no pack after the first failure; it always asks in the order of its list |
| D-pack-6b-7 | Which threads? | Threads made for the call, 4 (`Limits::default`), at most 8 | As gate 6a. The search pool of the process is gate 7 |
| D-pack-6b-8 | Does `count` use `Question::count`? | No. It counts the joined query, as every caller | One path to prove. `Question::rows_of` gives the rows that every caller needs |
| D-pack-6b-9 | Refusals | The live part is built first, so every refusal of a filter comes with the words of before. **Corrected by D-pack-int3-2:** see "Refusals" below | The word limit of `contains` in `text` is met only by the live part. That of `errorText` is met by both parts |
| D-pack-6b-10 | Two live documents that name one row | An error of the search: the store is against rule I4 | Rule 5 of section 0. The pass over the columns sees it for free |
| D-pack-6b-11 | A query with a text is run on another snapshot than its own | An error, with words of its own | Its dead rows came from one snapshot. No caller does it. A guard for a later caller |
| D-pack-6b-12 | The kind of the error of a damaged pack in a search | `Error::Index` with the io error inside, and the name of the file | The answer runs inside a query of the index. Gate 3 gives `Error::Io` for a read (D-pack-3-10). The text is the same |

### Refusals (D-pack-6b-9, corrected)

- **`text`:** a pack has no word limit. So a store with packs can answer where the control refuses (8.4 says so).
  Read, not run.
- **`errorText`:** its text is in the index, so the pack part meets the word limit (16,384 words in one segment).
  This page said that it does not. The review found it.
- **The order** is that of the engine: the error text after the texts of its level, `not` last. A segment with no
  row left is not asked. Test: `a_filter_that_the_control_answers_is_not_refused`.
- **One case is left.** The lists of a pack say "maybe" for a phrase over 8 words, or in another order of its words.
  The error text is asked before the texts of those rows are read. When no row has the phrase, packs refuse and the
  control says 0. Test: `a_refusal_that_only_packs_give_is_left`.
- A refused call gives no wrong answer, and a refused delete deletes nothing.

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

`cargo test --release -p magpiedb --test pack_store_search --test pack_delete_not_text -- --nocapture`
prints every count below. Made-up text only. The files run in every build since the format step.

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
| `a_delete_with_not_around_a_text` (`pack_delete_not_text.rs`) | finding L1: the test of the reviewer, with a compare | 2 filters |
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
the whole file runs in both modes of the build: pieces on, and `--features pieces-off-default`.

### The test of L1 was seen to fail

- The reviewer's test printed both answers. Here it compares them, with the same stores and the same two filters.
- On the base of this branch (`23cbba9b`, the code before gate 6b) it FAILED: the store with packs deleted 3
  traces, the control 1. The run is `results/pack-gate6b/l1-on-the-base.txt`.
- On this branch it passes: both delete the one trace that does not say `keep`.

## After this gate

The report below is of the day when the gate was done. Later work changed these points of it:

| point of the report | now |
|---|---|
| no work limit, no memory account, lists do not stop early, change (b) | gate 7 built them: `agent-pack-lists.md` |
| no limit for the threads of the process; the live rows read again for each call | gate 7: 8 helpers for all calls. The live rows are still read for each pack of a call |
| no bound for the sets of conditions on facts | gate 7 reserves one set for each condition (`Question::working_sets`) |
| a pack with an old tokenizer number | gate 8 reads it with no list: `agent-pack-purge.md` |
| the refusal that differs is not tested | "Refusals" above, with two tests |
| two places cut a filter into conditions on facts | one place, `facts_of_level` |
| no review | `review/pack-gate6b.md` on `claude/review-pack-gate6b`. Its five findings: `review/pack-int3.md` |

**The planted bugs.** The review planted 12 more, and 7 of them failed no test of this gate. Its tests are in the tree now
(`pack_store_search_control.rs`), with new ones for the bugs that no test of the review caught.

## Report

The report is of gate 6b, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 6B DONE fc8ffb80

- `fc8ffb80` is the last commit of code and tests. The commits after it change this page and result files only.
- The stop rule of the gate: one wrong count, a count that depends on the order of the packs, one deleted trace
  that the control keeps. **No test found one.**
- **One caller is not exact, and says so:** the recount of `why` for a word of one text field (D-pack-6b-5). It
  gives no wrong count and no error. If that is not enough for "done", this gate is PARTLY.
- One cloud machine, 4 CPUs, Linux, root. Counts, no times. Nothing here says that a search is fast.

### The base

- The branch was made from `origin/claude/pack-search-fixes` at `23cbba9b`: its code commits.
- 90 minutes after the start of this work `review/pack-search-fixes.md` was not on that branch. So its head of
  then (`7b2083c4`: a page and a plant script) was merged in, and the work went on.
- The page came later (`SEARCH FIXES DONE 1aaf65b8`). The head with it, `ce0e8c0a`, is merged in too.
- **No library code came with the two merges:** one assertion of `tests/pack_search_control.rs`, pages, a script,
  a result file. The test runs of this report were made before the second merge.
- **After the second merge** two files ran again in the test format: `pack_search_control` (14 passed, 2
  ignored) and `pack_delete_not_text` (2 passed). The four modes did not run again.

### The callers

The table "The callers" above. In short:

| state | callers |
|---|---|
| right, with a test against the control | `count`, `search`, `search_query`, `aggregate`, `aggregate_query`, `export`, `find_traces`, `find_trace_ids`, steps and `anyOf`, `internals::TraceReader`, `aggregate_scores`, `check_contract`, `check_contracts`, `verify_contract`, the groups of `why_traces`, `delete_traces` by a filter (at the call, on the writer thread, at a replay) |
| not exact, and says so | the recount of `why_traces` for a word of `input` or `output`: the counts of the runs that were read, `allRuns` false (D-pack-6b-5) |
| refuses | none |
| no text condition | `find_sessions`, `get_session`, `diff_traces`, the reads by id, the drop by time, `delete_user`, `delete_session`, the saved sums |

### Test counts, in each mode

Each mode: `cargo test --release -p magpiedb <features> --no-fail-fast -- --test-threads=4`, in a worktree of one
commit with target folders of its own. Each row is one run.

| mode | features | passed | failed | ignored |
|---|---|---|---|---|
| test format, pieces on | `--features test-next-format` | 1,150 | 2 | 62 |
| normal build, pieces on | none | 1,124 | 2 | 62 |
| normal build, pieces off | `--features pieces-off-default` | 1,124 | 2 | 62 |
| test format, pieces off | `--features test-next-format,pieces-off-default` | 1,150 | 2 | 62 |
| the server | `cargo test --release -p magpie-server --no-fail-fast -- --skip the_flags_of_the_login_are_checked` | 538 | 0 | 3 |

- **The 2 failures of every core mode** are `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root (known).
- **Which code.** The five rows ran on `ee45d648`. The code of the library is the same in `fc8ffb80`:
  `git diff ee45d648 fc8ffb80 -- crates/core/src crates/server crates/tantivy crates/s3` is empty.
- **The tests that came after `ee45d648`** are in the two files of the gate, which only the test format builds:
  `readers_count..`, `a_replayed_delete..`, and the new form of the `why` test. They ran on `fc8ffb80`:
  `pack_store_search` 9 passed, `pack_delete_not_text` 2 passed, with pieces on. With `test-next-format,pieces-off-default` too: 9 and 2 passed.
- **The server:** 1 test was left out by `--skip` (it waits for ever as root, known). 86 lines say SKIPPED: the S3 tests, no MinIO here. That is not a pass.
- `cargo check --workspace --all-targets`: no error. Two warnings of unused names in `crates/server/tests/s3/sync.rs`, a file that this branch does not change.

### A normal build is as before

- **The same answers.** With no pack `Store::build` gives the query of before (`build_live`), with no other step.
  A normal build has no pack: no payload names one.
- **The same bytes.** No file of the write path is changed. `results/pack-gate3/bytes.sh` writes one fixed input
  with a build of the base (`7b2083c4`) and with this branch (`67306987`): `results/pack-gate6b/bytes.txt`.

| compared | pieces on | pieces off |
|---|---|---|
| segment files of the span index, by SHA-256 | 27 of 27 the same | 27 of 27 the same |
| both commit payloads | the same | the same |
| answers of the store (every trace, session and span) | 2,137,398 bytes the same | 2,137,398 bytes the same |

**One input, one machine.** And the review of gate 3 found that two runs of ONE build can differ in the span index
(a merge that ends at another time). So one equal run each is a sign, not a proof.

### The planted bugs

`python3 results/pack-gate6b/plant.py <scratch folder>` plants each bug alone in a worktree of its own and runs
`pack_store_search` and `pack_delete_not_text` with 4 seeds of the property test. Result:
`results/pack-gate6b/planted.json`. **33 of 34 caught**

All 34 ran on `fc8ffb80`.

| # | the bug | in | tests that fail |
|---|---|---|---|
| 1 | a filter with a text asks no pack | `query.rs` | 11 tests: P, X, O, F, .. |
| 2 | a text below `and`, `or` or `not` is not seen as a text | `query.rs` | 6 tests: P, X, O, DR, .. |
| 3 | the conditions on facts of the levels below the first are not built | `query.rs` | P, X, O |
| 4 | the packs get the filter with no `not` | `query.rs` | 6 tests: P, X, O, DR, .. |
| 5 | the packs get the filter with no time range | `query.rs` | P, O, F, N |
| 6 | the live query answers for packed documents too | `packs/ask.rs` | P, O, DR, L1 |
| 7 | a deleted document keeps its row alive | `packs/ask.rs` | P, O |
| 8 | every row of a pack is dead | `packs/ask.rs` | 11 tests: P, X, O, F, .. |
| 9 | the last pack is not asked | `packs/ask.rs` | P, X, O, R, N |
| 10 | the answer of a pack is kept in the place of its turn, not of the pack | `packs/ask.rs` | P, O |
| 11 | a pack that fails counts as a pack with no row | `packs/ask.rs` | D |
| 12 | the rows of a condition on facts are those of the pack before | `packs/ask.rs` | P, X, O |
| 13 | a condition on facts takes the rows of deleted documents too, and of every document | `packs/ask.rs` | **none**: see below |
| 14 | the start of a row is the start of the row before | `packs/ask.rs` | P, O, F |
| 15 | the start of a row is 0 | `packs/ask.rs` | P, X, O, F |
| 16 | a document is found by its row in the first pack of the commit | `packs/ask.rs` | P, X, O, N |
| 17 | a document is found by the row after its own | `packs/ask.rs` | 9 tests: P, X, O, F, .. |
| 18 | count: the filter is built with no packs | `query.rs` | 8 tests: P, X, O, F, .. |
| 19 | search_query: the filter is built with no packs | `query.rs` | P, X, F |
| 20 | find_traces: the filter is built with no packs | `query.rs` | P, X, F, R |
| 21 | TraceReader: the filter is built with no packs | `query/trace_numbers.rs` | P, F |
| 22 | the sums: the filter is built with no packs | `group.rs` | P, F |
| 23 | the export: the filter is built with no packs | `export.rs` | P, F |
| 24 | scores by a filter: the filter is built with no packs | `score_agg.rs` | P, F |
| 25 | check_contract: the filters are built with no packs | `contracts.rs` | P |
| 26 | why: the groups are built with no packs | `why.rs` | P, W |
| 27 | why counts a word of a text with the index, also with packs | `why.rs` | W |
| 28 | check_contracts: the filters are built with no packs | `contracts.rs` | P |
| 29 | verify_contract: the filters of the run are built with no packs | `contracts.rs` | P |
| 30 | verify_contract: the population is built with no packs | `contracts.rs` | P |
| 31 | a query with a text runs on another snapshot with the rows of its own | `packs/ask.rs` | G |
| 32 | the delete by a filter: the filter is built with no packs | `store/delete.rs` | P, L1, L1 replay |
| 33 | the steps of a trace list: the rows of a step are built with no packs | `steps.rs` | P, X, F |
| 34 | no row of a pack is dead | `packs/ask.rs` | P, O |

**The short names:** P `every_caller..`, X the shared examples, O the orders and threads, F the fast paths, R the
readers, N `a_pack_with_no_row_inside..`, DR `a_dead_row..`, D the damaged pack, W the `why` test, L1 and L1 replay the
two tests of `pack_delete_not_text.rs`, G the unit test of the guard (run with `--lib packs::`).

- **Bug 13 is not caught, and changes no answer.** A deleted document names a dead row, or no row at all. The
  search cuts the rows of a condition on facts to the rows that are not dead (`b.and(inside)` in `search.rs`). That
  is my reading of the code, not a proof.
- **Bug 27 was not caught at first.** `why` drops a recount that does not agree with the runs that it read, and
  in the first test every packed run was read. The test now packs one run that `why` did not read.
- **One planted bug made a test wait for ever** in place of a failure: `readers_count..` waited for answers of a
  reader that had failed. A reader that ends now tells the writer.
- **Bugs caught by one test only:** 11 (D), 25, 28, 29 and 30 (P), 27 (W), 31 (G). Each of those tests is the
  only guard of its rule. The shared examples have no contract with a text, so P alone holds the contracts.

### The decisions

The table "Decisions" above, D-pack-6b-1 to D-pack-6b-12. Two of them are against a line of the design page:

- **D-pack-6b-3.** 8.1 says that `Words`, `Narrow` and the first exits of `Scan` are off with a pack "until each one
  is proven". They are on, in the live part only. The proof here is a test, on made-up text.
- **D-pack-6b-1.** 8.1 says "each text part gets two answers that add up". Here the whole filter of a call gets
  two answers. The answers are the same; the facts and the times cut the work of the pack part.

### What is NOT done

- **No work limit** (8.4). A `contains` over several words opens every frame that the lists cannot rule out, with
  no refusal. `--pack-scan-bytes` does not exist.
- **No memory account** (8.6). Every pack with a live row is opened at the first search with a text, and stays
  open as long as its snapshot. A full pack holds about 4 MB and more (8.6).
- **Lists do not stop early over packs.** A page of the newest spans with a text asks every pack, as a count does.
  The page is right. The order of 8.7 for lists is gate 7.
- **Change (b) of 8.7** is not built: the live part and the pack part do not run at the same time.
- **Not the search pool.** Each search with a text makes up to 3 threads of its own. Many searches at once make
  many threads. No limit for the process.
- **The live rows are read again for each call:** one pass over the two columns of every segment. The design
  (section 9) keeps them by segment and delete number. Not built.
- **Each segment is walked document by document** to find the packed documents of the answer. The entries of 8.5
  are not built.
- **The recount of `why`** for a word of one text field (D-pack-6b-5).
- **No bound for the sets of conditions on facts.** `review/pack-search-fixes.md` asks gate 6b for one
  (D-pack-6a-fix-5). The glue keeps one more set for each such condition and each pack with a live row, for one
  call. A filter with 1,000 conditions under one `or` and 200 full packs: about 13 GB (1,000 x 200 x 65,536
  bytes; calculated, not run).
- **Why it is left:** no public option makes a pack, and the memory account is gate 7. The other way, `look` with
  the caller's `Rows`, is a change of `search.rs`.
- **A pack with an old tokenizer number** (3.12): no way that uses no list. Gate 8.
- **The refusal that differs** (D-pack-6b-9) is not tested.
- **The kind of the error** of a damaged pack in a search is `Error::Index`, not `Error::Io` (D-pack-6b-12).
- **No time is measured.** No real data set was read. No `docs/FINDINGS.md` section and no number in
  `docs/PLAN.md`: the decisions have the names of this page.
- **Not run:** the Node and Python packages (no JSON shape changed), `bench/magpie/run.sh`, the crash test, the
  S3 tests (no MinIO), a debug build, a server test with a pack (the server crate has no test format).
- **No review by another builder yet.**

### What the builder of gate 7 must know

- **The work limit goes into `PackRows::ask`** (`packs/ask.rs`). Today each thread calls `Question::rows_of`. Split
  it: `lists` for every pack, add up `Asked::work`, refuse, then `look`. The sum is the same in every order.
- **A replay must lift the limit.** `Writer::delete_traces` lifts `word_limit` on the view for a delete that ran
  in its first run. `PackRows` does not read the view: give it the limit through `Store::build`.
- **Lists:** the query of a filter with a text is a `BooleanQuery` now, so `top_by_time` takes no short way
  (`Words::few`, `short`). To stop early, `PackRows` must give its rows by time. `Asked::frames` and the frame
  times are there for it.
- **`At` is made for each call.** It keeps the live rows for the conditions of that call only. A place to keep
  them longer is the `Set` of a snapshot, by segment and delete number.
- **The answer of a query is kept in the query** (`PackRows::found`). It is of one snapshot. A query that is run
  on another snapshot is an error.
- **Threads and order** have test hooks for the process: `testing::pack_search_order`. Use them for "the same
  page in every order".
- **A condition on facts** is answered by one pass of today's query over the span index, for all packs
  (`Asking::got`). It holds one bit for each row of each pack with a live row, for each condition: bound it
  first (above, and D-pack-6a-fix-5).
- **Two places cut a filter into conditions on facts:** `level` of `pack/search.rs` and `Store::pack_facts`. A
  difference is an error of the search ("the store did not build"), never a wrong answer.
- **`why`:** an exact recount needs "the part is in the output of the row". `search.rs` reads the output of a
  row as a text of its own (`agent-pack-search.md`, "The look at texts"), but its lists do not say which text.
- **Measure first.** Nothing of this gate was timed. The pass over the columns and the walk of each segment are
  work for every search with a text.
