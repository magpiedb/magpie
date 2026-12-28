VERDICT: (open, the review is in work)

# Review of the first load, step B (D757, D758, D759)

The change: `git diff 2e87311e a51553d2`, three commits. Reviewed on Linux, 4 cores, 2026-12-28.
This file grows part by part. The verdict line is set at the end.

## Part 1: the read of the diff

No defect found by reading. What was checked, and why it holds:

### D757 (`cut.rs`, `seen.rs`, `tokenizer.rs`)

- **`piece_end`, the three rules.** Before, a cut that had under 8 words jumped from word end to word end until the
  count was 8. Now it asks for the word at position 7 from the start of the piece. Both end at the end of the same
  word, or of its run of pairs. A piece that starts in a safe place has the same words read alone as inside the text.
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

Three small things, all LATER, are in the findings list at the end.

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

The shapes: empty; one character again and again (a letter, Han, Thai, Korean, a backslash, a zero width space, a
mark, an emoji); Han only; pairs only; plain words; few words between runs of one sign; words of every script with
no sign between them; escapes; words of 127, 128, 255, 256 and 300 bytes; all mixed. One text of six has an end of
250 to 261 bytes with no word, one of six a start with no word. Targets 64, 256 and 1,024.

Not in this run: a text after an earlier text (`Earlier` is not in `internals`). That case is in the stores below,
and in the judge of the change, which I ran with 8 other seeds (see the test counts).

### Stores: 210 random stores, three stores each

`difftest store 3 150`, and `DIFF_BIG=1 difftest store 1000 60` (more writes of 512 KiB or more). Each seed makes
chats whose inputs start as the inputs before them, in small and large writes, with commits, upserts and a forced
rebuild of dirty hours in between. A third of the seeds has a log, two thirds have the spool. Each seed is written to
a store with pieces and to a control with no pieces.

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

## Part 4: the test counts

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
