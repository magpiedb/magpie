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
