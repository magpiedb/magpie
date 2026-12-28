VERDICT: GO ON

# Review of gate 3 of the tight pack: reading documents (ANU-157)

Reviewed: `origin/claude/pack-gate3` at `fee30b0`, against `9be55b2` (where the gate begins) and `main` at `1f5854d`.

**In short.** No reader gave an empty or a wrong text for a packed span of a store that the engine wrote. A build with packs
off writes what `main` writes. One finding of "Later" must be done **before gate 5 can publish a pack in a real store**: L1.

## Must fix now

None. No finding is on a path that a normal user takes: only the test publish can make a pack.

## Later

### L1. A delete with `not` around a text deletes packed traces that it must keep (before gate 5)

- **Where:** `crates/core/src/store/delete.rs:180` (`delete_traces`), with `crates/core/src/query.rs:1649` (the text condition).
- **Why it matters:** it loses data. A packed span has no word in a list, so "does not have the word" is true for it.
  "Delete each run that does not say `keep`" then deletes packed runs that say `keep`.
- **The plan page** says of `not` only "was not tested" (D-pack-3-16). Gate 5 can be built before gate 6.
- **Command:** `review/run.sh /tmp/r a_delete_with_not -- --nocapture`

```
delete, trace-not: with packs (Ok(3), [false, false, true, false]), control (Ok(1), [true, true, true, false])
delete, span-not:  with packs (Ok(3), [false, false, true, false]), control (Ok(1), [true, true, true, false])
```

The list says which of 4 traces are left. The control deletes 1 trace, the store with packs deletes 3.

- **Proposed fix:** until gate 6 is done, a query or a delete with a text condition (`text`, not `error_text`) on a snapshot
  that has a pack is an `Error::InvalidQuery`. That also stops a silent count of 0. A test holds it.

### L2. No test of the gate guards the payload that an open writes after a stopped drop or delete

- **Where:** `crates/core/src/store.rs:4042` (`finish_spans`). The code is right.
- **Why it matters:** with `payload` for `span_payload` there, the pack list is lost, and every packed text with it.
  All tests of the gate pass with that bug. With a write log the replay commits again and hides it.
- **Command:** `python3 review/plant.py /tmp/p "ends a drop"`. Result: `builder: []`,
  `reviewer: [a_stop_between_the_two_commits_keeps_the_packs]`.
- **Proposed fix:** take that test from `review/tests/review_pack_docs.rs`. It needs its case with `Durability::None`.

### L3. Rule I4 passes three stores that are wrong

- **Where:** `crates/core/src/packs.rs:381` (a document with neither number is skipped), `:409` (the flags are only
  looked for, not compared with the row), and no look at `next_pack`.
- **Why it matters:** the first case is a silent EMPTY TEXT from `get_span`. The check tool of a later gate would call the
  store good. It needs a store damaged by a fault or by hand: no path of the engine makes one.
- **Command:** `review/run.sh /tmp/r -- --nocapture | grep "review gap"`

```
both numbers lost: rule Ok(.. packed: 5, dead_rows: 1 ..), get_span Ok(("", ""))
the flags say no text, the row has two: rule Ok(..), get_span Ok(("the input of 2", "the output of 2"))
next_pack is the id of a pack that is there: rule Ok(..)
```

- **Proposed fix:** the rule refuses (a) a document with no numbers, no own text, no pointer and `has_input` or
  `has_output`; (b) a packed document whose flags are not "the text of its row is not empty"; (c) a `next_pack` that is
  not over every id of the list.

### L4. "Nothing was changed" is not true for a writer

- **Where:** `crates/core/src/packs.rs:198` (the words); `store.rs:6288` removes files before `store.rs:6306` opens the packs.
- **Why it matters:** the operator who reads this has a damaged store and will trust the sentence. Only files that no commit
  names go, and the spool. The builder's report says it; the error does not.
- **Command:** `review/run.sh /tmp/r a_refused_open -- --nocapture`. Output:
  `files that went: ["0123456789abcdef0123456789abcdef.store"]`.
- **Proposed fix:** open the packs right after the door, before the spool and `remove_unfinished`. Or take the sentence out.

### L5. A pack can change which of two copies gives a long preview

- **Where:** `crates/core/src/query.rs:2504` (`Of::Starts`). This is an old fault of `main`, known as D142
  (`docs/DESIGN-UPGRADE.md`), not of this gate.
- **What:** one span id written twice with `write`, both texts with the same first 200 characters. `find_traces` with
  `preview_chars` over 200 takes the first copy in the index. A pack moves the documents, so the answer can change.
- **On `main` with no pack:** the other copy came in 8 of 20 new stores with the same two writes
  (`review/tests/review_two_copies.rs`, run in a tree of `main`). With packs: seed 50 of the random test showed it, 4 of 4 runs.
- **Proposed fix:** a line in `pack-design.md`: "a pack changes no answer, but for D142". Or fix D142: with more than one live
  copy that fits, take the least by the copy order.

### L6. A read-only open waits 10 seconds for a pack that cannot come right

- **Where:** `store.rs`, `Follow::open`: each error of `Set::open` is tried again until `READ_WAIT_MS`.
- **What:** right for a file that is not there. A file of another length, or a wrong name, is damage. The answer is right, but late.
- **Command:** `review/run.sh /tmp/r a_read_only_open_of -- --nocapture`. Output: `waited 10 whole seconds, then: .. the store is damaged`.
- **Proposed fix:** none needed now. Gate 9 can stop at `InvalidData` when `meta.json` is still the same.

### L7. Two more planted bugs that no test catches

- `Set::open` takes over an open pack by its id alone (`packs.rs:191`). Not reachable now: a pack has one generation. **Gate 8
  needs a test:** a reader that is open over a pack that is made again.
- `UnpackedScorer::seek` without its look (`packs.rs:318`). A delete never calls `seek`. A test of the scorer alone would hold it.

### L8. An old test of `main` fails now and then

- **Where:** `crates/core/tests/bulk_pieces.rs:536`, `the_words_of_a_load_are_made_side_by_side`. Not a file of this gate.
- **What:** it wants the same count of pieces from four loads. The count is not always the same: 871 against 870.
- **On `main` too, with the same numbers:** `main` failed 1 of 100 runs, the branch failed 4 of 100, both with
  `--features pieces-off-default`. The rates are too small to compare. I did not look for the cause.
- **Proposed fix:** find out why the count of pieces is not fixed (`next_piece` moves too, see check 2), then the test.

## What was checked

| # | check | what ran | result |
|---|---|---|---|
| 1 | Texts | own random test, seeds 0 to 229 | no difference but L5 |
| 2 | Packs off | own input, `main` and branch | the same |
| 3 | Snapshots, threads | own tests, thread sanitizer | no fault, 0 reports |
| 4 | Lost, cut, damaged | own tests, 400 files behind right checksums | no panic |
| 5 | Rule I4 | 3 stores that it does not see | L3 |
| 6 | Writes after a publish | in the random test; a stop between two commits | right, but L1 |
| 7 | A crash | 244 stops | 0 bad stores |
| 8 | Planted bugs | 12 of mine | the builder's tests catch 9, with mine 10 |
| 9 | Four modes | all four | the 2 known for root, and L8 once |

### 1 and 6. The random test

`REVIEW_SEEDS=30..230 review/run.sh /tmp/r random_calls -- --nocapture` (and `0..30`). A store and a control get the same 60
random calls. Every 6 calls, all reads of the store and of a read-only follower are compared with the control.

| in seeds 30 to 229 | count |
|---|---|
| answers compared | 312,238 |
| packs published | 1,125 |
| writes; replaced spans; second copies of one id | 4,573; 694; 718 |
| deletes of a trace; by a filter; drops by time | 466; 515; 497 |
| merges; reopens (with a log to apply, pieces on and off) | 516; 459 |
| score writes; rebuilds of hours switched on or off | 484; 482 |

- Seeds 0 to 29: 48,360 answers, 156 packs. Every fourth seed masks its texts.
- **What is left out:** previews of traces over 200 characters, for a trace with two copies of an id (L5). There the first 200
  characters are compared.

### 2. Packs off

- `review/bytes.sh /tmp/b`: an input with scores, a drop, a filter delete, masking, replayed logs and a purge, in 4 settings.
  2,984,811 bytes of answers are the same in each.
- The files of the span index are the same in each pair. In `traces/`, 3 files differ between `main` and the branch, and also
  between two runs of the branch.
- **Two runs of ONE build can differ in the span index too.** In 100 runs each, `next_piece` was not 250 in 7 runs of `main` and
  in 5 of the branch. When a merge ends also differs. So a compare of one run each proves less than `bytes.txt` says. I found no
  difference that only the branch has.

### 3. Snapshots and threads

- Two reader threads on the writer's store and one on a read-only store, while 24 packs were published: 3,299 rounds of
  reads, each with the right text.
- **Thread sanitizer:** the same test with 6 packs, 524 rounds, **0 reports**. Nightly 1.103.0, `-Zbuild-std`. The C code of
  zstd was not built with the sanitizer.
- A follower whose new pack is lost: the refresh is an error with the name of the file, and the old snapshot still reads.

### 4. Damage

`review/run.sh /tmp/r damage_behind -- --nocapture`: 400 files with one change, all checksums and the commit made right again.
Each file: 30 spans read, and an export, a trace and a page.

| the change is in | files | right texts | errors | other texts |
|---|---|---|---|---|
| the directory | 199 | 3,270 | 2,700 | 0 |
| the numbers of the footer | 67 | 30 | 1,980 | 0 |
| a packed frame | 67 | 1,646 | 228 | 136 |
| the start text | 67 | 908 | 168 | 934 |

- No panic. Each error of `get_span` names the file.
- **The "other texts" are no fault of the reader:** such a file is a right file of another text. No checksum can say more. Only the
  check against the source (5.3) can, before a publish.
- Names such as `../meta.json` in the payload, one pack twice, and a payload with no list: an error, never a text.
- A backup of a store with packs fails with the name of the file and leaves no copy. That is better than the plan page says.

### 7. A crash

`review/crash.sh <binary of review_crash_child> /tmp/c`: a process is killed before and after each of the 122 calls that a
publish makes (create, write, fsync, rename, unlink, mkdir), over all threads.

- 244 stops, 244 killed at their call, **0 bad stores**. The next pack was then published in each store.
- 211 stores had the old state, 33 the new one, none a part. A file that no commit names stays in `packs/` (known, gate 5).
- A kill of the process is not a loss of power: the pages of the system were not lost.
- A drop, a delete, a replaced packed span and a late span, each stopped between its two commits: right after the open.

### 8. Planted bugs

`python3 review/plant.py /tmp/p`; the result is `review/planted.json`. Not caught by the builder's tests: numbers 3, 5 and 6 of the
file (L7, L2, L7). Number 5 is caught by my test. The other 9 are caught by one builder's test or more.
I did not run the builder's own 36 bugs again.

### 9. The four modes

`cargo test --release --no-fail-fast -p magpiedb [--features ..] -- --test-threads=4`, a target folder for each.

| mode | passed | failed | ignored |
|---|---|---|---|
| `--features test-next-format` | 1,094 | 2 | 51 |
| `--features test-next-format,pieces-off-default` | 1,094 | 2 | 51 |
| normal | 1,078 | 2 | 51 |
| `--features pieces-off-default` | 1,077 | 3 | 51 |

Two are the known ones for root, in each mode: `a_cleanup_that_fails_does_not_hide_the_cause` and
`check_only_reads_and_every_command_removes_a_leftover`. The first three counts are
those of the builder. The third failure of the last mode is L8.

## What I did not run

- The server, S3 (no MinIO), the Node and Python packages, `bench/magpie/run.sh`.
- A loss of power, a full disk, a disk that gives errors.
- An upgrade in place of a store with packs (gate 9).
- No time was measured: this is a shared cloud machine.
- `review/bytes.sh` ran one indexing thread only, as the builder's.
