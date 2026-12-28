VERDICT: GO ON

# Review of gate 6b: search in a store with packs

Under review: `origin/claude/pack-gate6b` (`3435c178`) against `origin/claude/pack-int`. No product code is changed here.

## Findings

**No MUST FIX.** No count, list, sum, group, export, step, contract or delete was wrong in any test.

### 1. SHOULD: a store with packs refuses a filter that the control answers (`errorText` in parts of words)

- **Where:** `crates/core/src/packs/ask.rs:209` (`facts_of`: over the whole index) and `crates/core/src/pack/search.rs:624` to `:627` (`level`: the facts are the first leaf).
- **See it:** `cargo test --release -p magpiedb --features test-next-format --test pack_store_search_review a_filter_that_the_control_answers_is_not_refused -- --nocapture`. It FAILS on this branch, on purpose.
- **What happens:** `errorText` with `contains` over several pieces has the word limit (16,384 words in one segment). The engine asks it last, and only in segments where a document is left. The packs ask it first, in every segment.
- **Two filters differ:** a text that no span has, and a time range with no span in it. The control says 0. With packs: "match more than 16384 different words".
- **Who meets it:** a store with many different numbers in its errors. The refusal's natural way out, a shorter time range, does not help there.
- **Not a wrong answer:** the call is refused, and a delete by such a filter deletes nothing. A replay lifts the limit (`build_live` reads `word_limit`).
- **The page is wrong about it:** D-pack-6b-9 says that the word limit "is met only by the live part". Design 8.4 allows two stores to differ in a refusal, but its text speaks of the other direction.
- **Proposal:** make `errorText` a leaf of its own, after the time range and the texts. Give `Rows::fact` the rows that are still inside, and skip a segment with no document of them. Then correct D-pack-6b-9.

### 2. SHOULD: the page of the gate ends with an empty report, and the count of planted bugs is not the claimed one

- **Where:** `crates/core/docs/agent-pack-store-search.md:203`: `## Report` is the last line. Line 5 promises the report.
- **The claim** under review was "34 planted bugs are caught". `results/pack-gate6b/planted.json` says 33 of 34; bug 13 fails no test. The commit message of `3435c178` says it right.
- **Bug 13 is harmless** by my reading too: `eval` cuts the rows of a fact to `inside`, and no dead row is in it.
- **Proposal:** write the report, with 33 of 34, the reason for bug 13, and what is not done.

### 3. SHOULD: seven of my 12 planted bugs fail no test of the gate

- **See it:** `python3 review/pack-gate6b-plant.py <scratch folder>`; the table is below.
- **The one that matters:** bug 11. The spans of `costAbove` of a contract are never compared with a text and a pack, so a wrong cost would pass (`crates/core/src/contracts.rs:1196`, `cost_q`). The code is right today: my random test asks it.
- **Next:** bug 9 (a damaged pack at the first door of a delete) and bug 5 (D-pack-6b-6, the error of the first pack) are written promises with no test.
- **Proposal:** take `costAbove`, the damaged packs in every order and the refusal of a fact from `pack_store_search_review.rs` into the tests of the gate.

### 4. LATER (gate 7): one call asks the same packs more than once

- **Where:** `crates/core/src/steps.rs:469` and `:527`: the filter of a step is built for the index part and again for the check. `crates/core/src/store/delete.rs:216` and `:347` do it for a delete, where it is needed.
- **Seen** with `testing::pack_search_counts` on 5 packs: a count asks 5, a list of traces with one step asks 10. A temporary test, not kept.
- **It matters for the work limit** (8.4): "the frames that ONE call must open" would count each frame two times.
- **Proposal:** keep the built query of a step between the two places. `PackRows` keeps its answer already.

### 5. LATER (gate 7): a condition on facts reads the whole index before the time range

- **Where:** the same lines as finding 1. A flat filter with a text, a kind and one hour reads every document of that kind.
- **Not measured:** no timed run was allowed here.
- **Proposal:** the same change as finding 1.

## My planted bugs

`python3 review/pack-gate6b-plant.py <scratch folder>`, 12 places that the builder's list does not have. Raw: `review/pack-gate6b-planted.json`.

| # | the bug | a test of the gate fails | a test of this review fails |
|---|---|---|---|
| 1 | a condition on facts is asked of the first segment only | yes, 5 | yes |
| 2 | the start of a row can come from a row of another pack | yes, 2 | yes |
| 3 | a seek of the live part can stop on a packed document | **no** | **no** |
| 4 | the live part can begin on a packed document | yes, 3 | yes |
| 5 | of several packs that fail, the error is the one of the last | **no** | yes |
| 6 | a refusal inside a condition on facts comes back as a damaged pack | **no** | yes |
| 7 | two live documents that name one row are no error of a search | **no** | **no** |
| 8 | no limit on the threads of a search | **no** | **no** |
| 9 | the first door of a delete by a filter asks no pack | **no** | yes |
| 10 | the index part of the steps asks no pack | yes, 3 | yes |
| 11 | the cost of a contract is of the live spans only | **no** | yes |
| 12 | a kept state forgets the first position that needs the very next word | yes, 7 | yes |

The tests of the gate catch 5 of 12. With the tests of this review 9 of 12 are caught. The three that no test catches:

- **3:** no caller of today seeks in this query, by my reading; a guard.
- **7:** a guard for a store that is already damaged; the read of texts has the same gap (`pack_rule.rs`, way 2).
- **8:** the start value is 4, so only the test door goes over 8.

The random tests ran with fewer seeds here than in a normal run (4 of the builder's, 6 of mine). For bugs 1 to 5 and 8 to 12 "the tests of the gate" are `pack_store_search`, `pack_store_search_l1`, `pack_docs` and the unit tests of the packs. Bugs 6 and 7 also ran `pack_rule`, and bug 12 the two files of gate 6a.

## My tests

`crates/core/tests/pack_store_search_review.rs`, also as `review/pack-gate6b-tests.patch`. Made-up text only.

| test | what it holds | result |
|---|---|---|
| `a_store_with_packs_answers_as_the_control_after_any_step` | random stores, 14 random steps each, 12 or more calls for each filter, against the control | pass |
| `readers_next_to_a_publish_a_replace_and_a_delete` | 3 readers next to all four: no span two times, no half of a run | pass |
| `a_text_at_an_edge_and_the_largest_text` | a phrase over the edge of a frame at 24 places; a text of `MAX_ROW` bytes, and one byte more (it stays live) | pass |
| `packs_with_no_text_and_packs_with_no_live_row` | empty texts; packs emptied by a delete, a replace, a drop | pass |
| `one_trace_in_many_packs` | one trace in 40 packs and a live row: steps, root, two texts | pass |
| `a_store_goes_on_after_a_delete_that_a_damaged_pack_stopped` | the first damaged pack is named in 20 orders; the store still writes, deletes, opens | pass |
| `a_refusal_of_a_condition_on_facts_stays_a_refusal` | `InvalidQuery`, not damage | pass |
| `a_filter_that_the_control_answers_is_not_refused` | finding 1 | **FAILS** |

**What the random test has that the builder's has not:**

- words that are parts of each other, and texts cut at any character;
- the shape of the product and random shapes;
- a replace that moves a span in time, and copies of one span id;
- the delete of a user and of a session, and the drop by time;
- filters by session, service, environment, trace id and number attributes;
- empty and turned time ranges, and an empty `or`;
- `costAbove`, `heldOut` and `anyOf`.

**Seeds:**

- 0..16, the normal run: 1,344 filters, 404 with a row in the control.
- 100..260: 13,440 filters, 3,957 with a row. No difference.
- 0..60, before the contract calls were in the test: 5,040 filters. No difference.
- The builder's property test with seeds 1000..1040: 2,960 filters, 104,480 answers. No difference.

## Test counts

One cloud machine, 4 CPUs, Linux, as root.

| run | passed | failed | ignored |
|---|---|---|---|
| `pack_*` with `test-next-format` | 102 | 1 (finding 1) | 13 |
| `pack_*` with `test-next-format,pieces-off-default` | 103 | 1 (finding 1) | 13 |
| `pack_*` with no feature | 70 | 0 | 13 |
| `--lib` with `test-next-format` | 250 | 0 | 19 |

- These runs had 6, 7 and 0 tests of mine. The last form of my file (8 tests) ran after them in both feature modes: 7 pass, 1 fails (finding 1).
- Every test of the builder passes.
- `cargo check --workspace --all-targets`: no error, without and with `--features magpiedb/test-next-format`.

## Not checked

- **No time and no memory** was measured.
- **The other test files** of the core (the model test, the smoke test) and the Node, Python and server tests did not run.
- **S3** and a read-only store that follows were not in my tests. The builder's property test has the second.
- **The publish of gate 5** (a job on a thread, under traffic) is not in this branch: only the test-only publish.
- **A crash** in the middle of a delete or of a publish was not tried. A replay of a delete is only in the builder's tests.
- **Over 16,384 words in a `contains` of `text`**, where a store with packs answers and the control refuses: read, not run.
- **Real data** was not used. macOS was not tried.
- **Lists that stop early, the work limit and purge** are gates 7 and 8.

## Part 1: the diff, path by path

Read whole: every changed line of `src/`, `packs/ask.rs`, `pack/search.rs`. "Once" = a packed span and a live span are each counted once.

| path | packs of the same commit | once | dead rows | note |
|---|---|---|---|---|
| `query.rs` `count`, `search_query`, `trace_match` | yes, `spans()` / `all()` | yes | yes | |
| `group.rs` | yes | yes | yes | the saved sums take `kind` and `model` only |
| `steps.rs` | yes | yes | yes | the filter of a step is built and asked two times |
| `export.rs` | yes, the snapshot is now taken first | yes | yes | |
| `score_agg.rs`, `contracts.rs` | yes | yes | yes | |
| `why.rs` groups | yes | yes | yes | |
| `why.rs` recount | says that it cannot count | | | D-pack-6b-5 |
| `scan_stream.rs` | a test door only | | | |
| `query/trace_numbers.rs` | yes, for the life of the reader | yes | yes | |
| `store/delete.rs`, at the call and at its turn | yes | yes | yes | a replay lifts the word limit for conditions on facts too |

- **Once:** `Unpacked` cuts the live part to documents with no `pk_row`. `PackRows` gives only documents with it.
- **A publish:** searcher and packs change under one lock (`Store::all`). `PackWeight::docs` refuses another snapshot.
- **A trace half in a pack:** both halves are documents of one index, so a list joins them by the trace number.
- **Other readers of text words:** a search for `fs.input`, `fs.output`, `fs.w` found only `why_phrase`, which is off with packs.
