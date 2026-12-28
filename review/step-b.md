VERDICT: GO ON

# Review of the first load, step B (D757, D758, D759)

The change: `git diff 2e87311e a51553d2`, three commits of `origin/t3/store-once-first-load-step-b`. Reviewed on
Linux, 4 cores, 2026-12-28. No product code was changed. My tests: `review/step-b-tests.patch`.

**In short.** No wrong answer, no lost write and no damaged store was found: not by reading, not in 164,000 texts
and 210 random stores given to both builds, not in 480,000 more texts against the cutter from before. Of 12 planted
bugs the tests of the change catch 11. Two things of F226 are losses with no plan yet (findings 1 and 2).

## Findings

No MUST FIX.

| # | Class | Where | What |
|---|---|---|---|
| 1 | SHOULD | `docs/FINDINGS.md:13191` (F226) | The peak memory of a load went up by 17%, the cause is OPEN, and no plan says who finds it |
| 2 | SHOULD | `docs/FINDINGS.md:13168`, `crates/core/src/tokenizer.rs:495`, `cut.rs:151` | Texts with no space cost 3.5 to 21 times the work to cut, with no plan and no limit line |
| 3 | LATER | `crates/core/src/store/ahead.rs:134` | No test sees a lost error of the last flush of a spool record |
| 4 | LATER | `crates/core/src/wal.rs:503` | The length of a spool record is checked in debug builds only |
| 5 | LATER | `crates/core/src/cut.rs:180` | `cut_after` learns how many pieces were taken over only when `known` is called |
| 6 | LATER | `docs/FINDINGS.md` (F226, "the segments are the same") | The words say more than the files show |

### 1. SHOULD: the peak memory of `real-wildchat` is up 17%, and nobody owns the question

- **What.** F226 says: 1,808 MB before D757, 2,115 MB after, "The cause is not proven yet. OPEN." The rule of the
  repo is that a measured loss gets a plan. There is none, and no ticket is named.
- **How to see it.** `docs/FINDINGS.md:13191`. I did not measure it: the set is not on this machine.
- **A guess, not measured.** Pieces off uses 2,067 MB, close to the new number. The caller is faster now, so the
  queue to the writer may be full more of the time, as it is with pieces off. If so, the memory is the queue.
- **Proposal.** Before the next step: one run that prints the high mark of `Shared::queued` next to the peak, before
  and after D757. Then either a line "it is the queue, bounded by `max_queued_bytes`" in F226, or a ticket.

### 2. SHOULD: a long text with no space costs much more to cut, and F226 has no plan for it

- **What.** `results/pieces-load-step-b/hostile-d757.txt`: a Thai run of 1 MB costs 6,028 instructions for each
  byte (before: 1,734, 3.5 times). Thai with zero width spaces: 21 times. Thai and Latin with no space: 7.6 times.
- **Why it matters.** Thai, Lao, Khmer and Burmese are written with no spaces. A paragraph of one such run is a
  normal text. The work is linear, and no answer changes: it is time only.
- **The cause, from the code.** `inside_word(text, s, p)` reads back to the start of the piece when no edge is
  between, and then reads the words from there. `piece_end` asks two or three times for one piece.
- **How to see it.** The table of F226, section "Hostile texts". Not measured by me (no timed or counted run here).
- **Proposal.** A limit line in F226 with a ticket (ANU-81 if it is "rare"). For the code: `piece_end` keeps the
  last place that `inside_word` found to be inside no word, and the next ask starts there, not at `s`.
- I could not read Linear from this session (the connector did not connect), so a ticket may exist.

### 3. LATER: the error of the last flush of a spool record is covered by no test

- **What.** Planted bug P10 removes `to.flush()?` in `Ahead::prepare`. The buffer is then written when it is
  dropped, and an error there is lost. Every test passed, and my program saw nothing.
- **What goes wrong then.** A disk that fills in the last 64 KiB of a record is not named. The store goes on. A
  later rebuild of the hour reads a short record and fails the commit with "damaged", not with "the disk is full".
  No answer is wrong and nothing committed is lost.
- **How to see it.** Remove line 134, run the lib tests and the six test files: 0 failed.
- **Proposal.** Move the buffer and its flush into one function of `wal.rs` that takes `impl Write`. Then the test
  `a_span_of_the_spool_has_its_texts_as_they_are` gives it `Full(room)` too, with room for all but the last byte.

### 4. LATER: `debug_assert_eq!(at, len)` in `write_raw`

- **What.** The caller counts the bytes (`raw_bytes`), the thread writes them (`write_raw`). If the two ever
  differ, the next record of the file gets a wrong place. A release build does not look.
- **How to see it.** Planted bug P11 (8 bytes too many): only the tests with a rebuild from the spool fail, by the
  checksum. A user sees it at the commit after a rebuild: no committed data is lost, the load fails.
- **Proposal.** A real check that gives an error: one compare for each record. No known way to fail today.

### 5. LATER: `taken` in `Cutter::cut_after`

- **What.** `cut_after` reads the number of pieces taken over out of the closure `known`. It is right today: when
  pieces are taken over, a word follows them, so the loop runs and calls `known`.
- **Proposal.** `ends_after` gives the number back itself. Then the reason is not two functions away.

### 6. LATER: "the segments are the same" in F226

- **What.** `answers-d758.txt` compares the number of segments and the bytes on disk. The files themselves are not
  the same from run to run: two runs of 2e87311e on my seeds 3 to 22 differ in 221 of 626 files.
- **Proposal.** Write "the same number of segments". A reader takes "the same segments" for the same bytes.

## The planted bugs (part 3)

12 bugs, one at a time, in a scratch copy of a51553d2. For each one:

- all lib tests of `magpiedb` (`cargo test --release -p magpiedb --lib`);
- when they pass, the six test files; for P6 also the two tests of Tantivy;
- when those pass too, my program: `difftest cut 0 12` and `difftest store 0 15` against the code as it is.

| # | The bug | Caught by |
|---|---|---|
| P1 | D757 `inside_word`: only the first pair of a run of pairs is followed | lib: 5 tests (`every_text_is_cut_as_the_judge_cuts_it`, `the_map_of_the_words_is_the_list_of_them`, 3 more of `cut`) |
| P12 | D757 `piece_end`: the piece ends at the end of its 8th word, also inside a run of pairs | lib: 4 tests of `cut` (the judge among them) |
| P2 | D757 `last_word_end`: the last check of the 256 end bytes is gone | lib: 3 tests (the judge, `a_text_after_an_earlier_one_is_cut_as_alone`, the map) |
| P3 | D757 `Cutter::count`: the pieces after those taken over start at position 0 | lib: 4 tests (the judge, `a_cut_text_has_its_positions_and_identities`, 2 more) |
| P4 | D757 `Seen::cut`: the pieces taken over from an earlier text keep position 0 | lib: 2 tests of `seen` (`a_cut_text_has_its_positions_and_identities`, `a_chat_is_cut_where_its_steps_end`) |
| P5 | D757 `ends_after`: pieces are taken over also when no word follows them | lib: 2 tests (the judge, `a_span_that_comes_again_is_cut_the_same`) |
| P6 | D758 `PackedTokens::push`: a word is 0 positions long | Tantivy: both new tests. lib: `the_plan_is_the_reference`, `a_full_cache_is_emptied` |
| P7 | D758 `words_in`: the memory of the words of the stitches is not asked for | lib: none. `gate6_writer`: 10 tests |
| P8 | D759 `write_raw`: the checksum skips the output | lib: `a_span_of_the_spool_has_its_texts_as_they_are`, 1 more |
| P9 | D759 a record of the thread is read from byte 0 of its spool file | lib: none. `bulk_pieces`: 3 tests (`a_rebuild_reads_its_spans_from_the_spool` among them) |
| P10 | D759 the error of the last flush is not looked at | **nothing**: lib 0 failed, six files 0 failed, my program no difference (finding 3) |
| P11 | D759 the room of a spool record is 8 bytes too large | lib: none. `bulk_pieces`: the same 3 tests as P9 |

Caught by no test of the change: P10 only. P7, P9 and P11 are caught only by the six test files, not by a lib test.
The two worst kinds (a wrong position: P3, P4; a cut inside a word: P1, P12) each fail two tests or more.

## The test counts (part 4)

At a51553d2, Linux, 4 cores. Counts only, no times.

`cargo test --release -p magpiedb --test pieces --test pointers --test repeated --test bulk_pieces --test repeats --test gate6_writer -- --test-threads=4`

| Test file | Pieces on: passed, failed, ignored | `--features pieces-off-default` |
|---|---|---|
| `bulk_pieces` | 24, 0, 0 | 24, 0, 0 |
| `gate6_writer` | 14, 0, 4 | 14, 0, 4 |
| `pieces` | 27, 0, 0 | 27, 0, 0 |
| `pointers` | 53, 0, 0 | 53, 0, 0 |
| `repeated` | 5, 0, 0 | 5, 0, 0 |
| `repeats` | 4, 0, 0 | 4, 0, 0 |
| All | 127, 0, 4 | 127, 0, 4 |

`cargo check --workspace --all-targets`: exit 0, no error. No warning is in a line that the change added.

The judge of the cutter with 8 other seeds (the patch adds the test, ignored by default):
`cargo test --release -p magpiedb --lib -- --ignored other_seeds`: 1 passed. That is 480,000 texts more, half of
them after an earlier text, with the pieces, positions, end and first known place of the cutter from before.

The lib tests at a51553d2 with no change: `cargo test --release -p magpiedb --lib -- --test-threads=4`: 234 passed,
0 failed, 19 ignored. The two test groups of Tantivy that the change touches
(`cargo test --release -p magpiedb-tantivy --lib -- tokenized_string default_document`): 8 passed.

## What I did not check

- **No times and no instruction counts.** Every number of F226 is taken as written. One Linux machine with 4 cores.
- **No real data set.** `real-wildchat`, `real-swe-smith` and `real-lmcache` are not here. All my texts are made up.
- **The bytes of segments and documents.** Not deterministic between two runs of one build (part 2), so not compared.
  The document bytes of D758 rest on the two tests of the change, which P6 shows to work.
- **A full disk for real.** `tests/disk_space.rs` is for macOS. I read the code path and planted P10.
- **A crash in the middle of a spool write.** Read only: `open` removes the spool before it reads anything.
- **Texts of 4 GB, records over the size limit, more than 4 cores, macOS, Windows.**
- **The rest of the suite**: `model.rs`, `smoke.rs`, the server, Node, Python, S3, the stress runs.
- **`Earlier` in my own program.** A text after an earlier one is checked through the stores and the judge only.
- **Linear.** The connector did not connect, so I could not see if findings 1 and 2 have a ticket.
- **The 130 result files of the change**: checked only that the 72 files of real sets hold counts and no text.

# The notes of parts 1 and 2

## Part 1: the read of the diff

No defect found by reading. What was checked, and why it holds:

### D757 (`cut.rs`, `seen.rs`, `tokenizer.rs`)

- **`piece_end`, the three rules.** Before, a cut with under 8 words jumped from word end to word end until the
  count was 8. Now it asks for the word at position 7 of the piece. Both end at the end of the same word, or of its
  run of pairs.
- **A piece read alone.** A piece starts in a safe place, so its words read alone are its words inside the text.
- **A run of pairs** (Thai, Korean). The 8th word can start inside the pair before it. `inside_word(text, from, to)`
  then reads from the second half of a pair with no `paired` state. That gives the same pair, because a pair with a
  next character is made in both states.
- **`is_edge`.** A backslash is an edge, and the count of backslashes is lost after it. That changes only the second
  form of a word after an escape, which is inside the word. No place and no position depends on it.
- **`last_word_end`.** Each round ends next to an edge or an ASCII sign, so a part read alone has the words of the
  whole text. The early `None` is right: the last word ends at or before `end`.
- **The positions (`Cutter::count`).** The map is read for `text[from..end]`, which ends at a safe place. The pieces
  that are taken over keep the positions of the earlier text, as the identities did before.
- **`Seen::cut`, second loop.** An earlier text is always before the text in the write, so it is finished (or not
  cut, and then all pieces are counted from 0). A text of another trace gives pieces and no `from`: counted from 0.

### D758 (`plan.rs`, `span.rs`, Tantivy)

- The first pass counts the words of the seams upward, the second packs them downward. Both call `stitch` with the
  same arguments, so the count is exact. A wrong count is a panic (`as_bytes`, `push`), not a wrong document.
- `add_packed_tokens` writes what `add_leaf_field_value` writes for a `PreTokenizedString` with an empty text.
- The memory that a plan asks for changed (`words_in`, `Room`). That can change which text gets a plan, not an answer.

### D759 (`wal.rs`, `store/ahead.rs`, `store.rs`, `json.rs`)

- **The checksum** covers the two lengths, the JSON and both texts: every byte of the place. The header of the
  record (length, number) is not covered, and nothing reads it.
- **Only `Writer::read_span` reads the spool**, and it picks the reader by the place (`in_spool`). A store that had a
  log and is opened with none reads its old records as JSON: right.
- **The room** is counted in the caller (`raw_bytes`) and used in the thread (`spool_room`, `write_raw`). The spans
  do not change between the two.
- **A write that fails in the middle** fails the store before a place is given out.
- **What can differ from the old JSON: nothing.** A Rust `String` is valid UTF-8. `serde_json` writes every such text
  and reads the same text back, control characters too. A lone surrogate cannot be in a `String`; it became U+FFFD
  at the door, before any record. So the raw bytes and the JSON round trip give the same text.

What the read left over is in the findings above (3 to 6).

## Part 2: a difference for real

No difference was found. No seed to report.

**How.** One small program (`review/step-b-tests.patch`: `review/difftest/`), built two times: against 2e87311e
and against a51553d2, each in its own folder. Both print lines that depend only on the seed and on what the engine
does. `diff` compares the two outputs. All texts are made up by the program.

### The cutter: 164,000 texts

`difftest cut 0 164`, through `internals::Cutter`. For each text: `cut`, and `cut_after` with places that somebody
names (near, far, behind the end). Compared: every piece end, every position, the end of the text, the first known
place.

| What | Count |
|---|---|
| Texts | 164,000 |
| Bytes | 1,005,871,965 |
| Pieces | 1,669,622 |
| Texts with more than one piece | 81,335 |
| Batches of 1,000 texts that differ | 0 of 164 |

The shapes of the texts:

- empty, and one character again and again: a letter, Han, Thai, Korean, a backslash, a zero width space, a mark,
  an emoji;
- Han only, pairs only, plain words, escapes;
- few words between runs of one sign, and words of every script with no sign between them;
- words of 127, 128, 255, 256 and 300 bytes, and all of it mixed.

One text of six has an end of 250 to 261 bytes with no word, one of six a start with no word. Targets 64, 256 and
1,024.

Not in this run: a text after an earlier text (`Earlier` is not in `internals`). That case is in the stores below,
and in the judge of the change, which I ran with 8 other seeds (see the test counts).

### Stores: 210 random stores, three stores each

`difftest store 3 150`, and `DIFF_BIG=1 difftest store 1000 60` (more writes of 512 KiB or more).

- Each seed makes chats whose inputs start as the inputs before them, in small and large writes.
- Commits, upserts and a forced rebuild of dirty hours come in between.
- A third of the seeds has a log, two thirds have the spool.
- Each seed is written to a store with pieces and to a control with no pieces.

| What | 150 seeds | 60 seeds, large writes |
|---|---|---|
| Spans written | 51,826 | 41,665 |
| Answers compared (export, traces, counts, asks) | 28,626 | 12,797 |
| Asks (phrase, words, contains), with a hit | 24,265, 15,889 | 9,654, 6,446 |
| Answers that differ, before and after | 0 | 0 |
| Answers that differ from the control | 0 | 0 |
| Seeds where the thread next to the caller ran | 56 | 34 |
| Spans read back from the spool, each field compared | 59,624 | 54,325 |
| Spans read back from the log | 32,479 | 21,010 |
| Hours built again, their spans | 2,187, 19,248 | 1,819, 16,781 |

The asks are runs of words of the texts, any run of characters of a text with no spaces, and two words with one
left out or in the wrong order (a phrase that must not match). `testing::READ_BACK` was on: the store compares every
span that it reads back with the span that was written.

### The bytes of the segments: not compared, they are not deterministic

Two runs of the SAME build (2e87311e, seeds 3 to 22) gave the same answers and other files: 221 of 626 files had
another size or hash. Each store has random keys (`Seen::keys`), and where a segment ends depends on timing. So a
comparison of segment bytes between the two builds says nothing here.

The document bytes of D758 are compared inside the change (`plan::tests::packed`, `test_doc_with_packed_tokens`).
I checked those two tests by a planted bug (P6 below), not by a comparison of my own.
