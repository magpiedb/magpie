# Design: keep a repeated piece of text once, in the real store (ANU-72)

**Status: DESIGN. Build step 1 of section 10 (the file format, with nothing in it) is in the store: F56, D80 to D82. Bench step 1e (the phrase search) is done: F57, D83, section 6.1. Build step 2 (the cut, every piece own) is in the store behind a test switch: F58, D84 to D88. No pointer is built: no store is smaller yet, and `Options::pieces` still does nothing.** Date: 2026-12-01. Base: `main` at `a4f9bf8`. One machine.

**What changed.** This text replaces the first design (a piece was a document of its own). Four bench steps chose another shape (F48, F51, F52, F54; D75, D76, D78): a new piece stays in its span, a repeat is a pointer.
**The old text** is in git: `git show a4f9bf8:docs/DESIGN-PIECES.md`. Kept from it: the cut rule, the scope "one trace and one hour", the privacy argument. Its documents, its search and its build plan are gone.

A number here is **measured** (a file in `results/` or a FINDINGS section is next to it), an **estimate** (the method is next to it), or **OPEN**. No time was measured for this document.

## Summary

1. A text of 256 bytes or more is cut into pieces of about 1 KB by its content. A new piece stays in the span that brings it, stored and indexed as today. A piece that an earlier span of the same trace and hour holds is a pointer. There are no piece documents.
2. The index shape is the one of step 1d, with one change: a span lists the numbers of its own pieces (`p_in`, `p_out`), because after an `upsert` they need not follow each other. Schema version 10. Old stores go through export and import, as at every schema change.
3. The write log keeps the whole span, as today. A replay cuts again. Nothing about pieces is in the log or in the traces index, so `repair` does not change.
4. **Upsert rule.** The new version of a span owns its old pieces again, with the same numbers. No pointer changes. This is proposal C, kept.
5. **A piece the new version lost** and that another span still names: one of the spans that point to it is written again and becomes its owner, with the same number ("adoption"). This replaces the holder document (proposal A).
6. Why no holder: a second kind of document breaks five places that take every document of the span index as a span. And its text can be gone: a span written in the same commit cannot be read back.
7. The proposal has 11 gaps against the real write path (section 4.1). The two worst: a change of `started_at` moves an owner to another hour; and "a lost table costs space only" is false for an `upsert` of an owner.
8. Correctness never depends on the hash table in memory. The table finds repeats. The index is the truth for "who owns" and "who points".
9. Deletes of whole traces and drops by hour need no new code: owner and pointers have one trace and one hour.
10. Reads: `get_trace` reads no extra document. `get_span` reads the owners (median 0 to 2 other documents, F54). A page of search results with previews can read one more document per row: it must be counted before the default changes.
11. Search: a word search reads four lists in place of two (at today's time, F54). The phrase search over pointers comes from bench step 1e.
12. Memory: about 40 to 50 bytes per piece of a trace in the cache (estimate), at most 65,536 pieces per trace.
13. Build: 5 steps, each with the option `Options::pieces` off by default and a stop rule.

**The three biggest risks.** (1) The adoption path is rare and has many parts: a commit in the middle of a batch, reads, a rewrite of another span. (2) More work on the one writer thread (the cut walk, the table, the words list): the load can get slower. (3) Reads of one span of a very big trace look at every span of the trace to find an owner.

---

## 0. Words used

- **Piece**: a part of a long text, about 1 KB.
- **Own piece**: a piece whose text is in this span's document.
- **Pointer**: a piece of this span's text that another span's document holds. The span keeps only its number.
- **Owner**: the span whose document holds the piece.
- **Recipe**: the numbers of all pieces of one text, in order, own and pointers.
- **Run**: pieces with numbers that follow each other. One column value.
- **Table**: the writer's memory of one trace: hash of a piece to its number, per hour.
- **Hour** of a span: `started_at` divided by 3,600,000 (`HOUR_MS`).
- **Segment**: one set of files of the index. A merge makes one segment from several.
- **Commit**: the moment new spans become durable and searchable.
- **W**: the words fields `w_in`, `w_out`.

## 1. The shape

### 1.1 In plain words

- A text under 256 bytes stays whole, as today.
- A longer text is cut (section 1.3). Each piece gets a number from one counter of the store.
- The writer asks the table of the trace and hour: is this piece known?
  - No: the piece is **own**. Its text goes into `input` or `output` of this span. It is stored and its words are indexed with positions, as today.
  - Yes: the piece is a **pointer**. The span keeps the number (in the recipe and as a term `r_piece`). The words of the pointer pieces that the span's own text does not have go into the words field, with no positions.
- Own pieces that are next to each other in the text have positions that follow each other. Between two runs of own pieces there is a gap of 4,096 positions (`stay::GAP`), so a phrase query never matches across text that is not there.
- The bytes at the end of a text that hold no word (at most 256) are kept apart (`r_in_end`, `r_out_end`).

### 1.2 Example: three spans of one trace

All in one hour. A to G are pieces of about 1 KB.

| Write | Text | What the document gets |
|---|---|---|
| S1, the root, `upsert` at its start | input = A B C | `input`: 3 values A, B, C. `p_in`: run 1..3. `o_in`: 3 values. `r_in`: run 1..3. No `r_piece`, no `w_in` |
| S2, a model call | input = A B C D, output = E | `input`: 1 value D. `p_in`: run 4. `r_in`: run 1..4. `r_piece`: 1, 2, 3. `w_in`: the words of A, B, C that D does not have. `output`: 1 value E. `p_out`: run 5. `r_out`: run 5 |
| S3, a model call | input = A B C D E F, output = "ok" | `input`: 1 value F. `p_in`: run 6. `r_in`: run 1..6 (one value). `r_piece`: 1, 2, 3, 4, 5. `w_in`: the words of A to E that F does not have. `output`: "ok", as today (no recipe) |
| S1 again, `upsert` at its end | input = A B C, output = G | The old document goes. The new one: `input` A, B, C with `p_in` run 1..3 (**the same numbers**), `output` G with `p_out` run 7. S2 and S3 are not touched |

- The text of S3's input is read back as: pieces 1, 2, 3 from S1's document, 4 and 5 from S2's document (5 is in S2's `output`), 6 from its own.
- If S3's input were A F B H, with F and H new: `input` has the values F, an empty value (the gap), H. `o_in` says "a gap follows F".

### 1.3 The cut (kept from the first design; code: `crates/core/src/cut.rs`, `Cutter`; rule 2 is still in the bench only: `bench/magpie/src/pieces.rs`)

1. **End bytes.** The bytes after the last word, at most 256, are taken off.
2. **A known end piece first.** If a piece that ended an earlier text of this trace and hour starts here (same first 16 bytes, same hash, at least 8 positions, a safe border after it), take it.
3. **Else cut by content.** A gear hash over the bytes; from 256 bytes on, a cut where the top 10 bits are zero; forced at 8,192 bytes.
4. **Move the cut forward to a safe border** where the piece has 8 positions or more. Safe: between two characters, inside no word, not right after a backslash. The cutter runs the store's own tokenizer to find these places: no second copy of the word rules.

What follows, **measured** on 2,169,737 spans of seven data sets (`results/pieces-1d-TABLES.md` section 7):
- **C1**: the words and positions of a text are those of its pieces, one after the other. 0 texts differ.
- **C2**: a piece that is not the last of its text has 8 positions or more. 0 pieces differ.

Rule 2 needs the table. Rules 3 and 4 need only the text. This matters for the threads (section 3.2).

### 1.4 The scope: one trace and one hour

- A span points only to a piece of its own trace, owned by a span that starts in the same hour.
- Why the hour: `drop_before` removes every span before a whole hour (`whole_hour` in `store.rs`), not every trace. A trace that crosses the cutoff keeps its later spans. With one hour, owner and pointers are on the same side of every cutoff.
- Why the trace: a delete for privacy removes whole traces (D46). A piece is never shared between two traces, so never between two users.
- What the scope gives up (counted for the first design, `results/pieces-estimate/`): the hour costs 0 to 0.6 points of repeats against "one trace". "All traces of the store" would find 18 points more on real coding traces. That is a later step, only with data from real traffic.

## 2. The schema

`SCHEMA_VERSION` 10 (`crates/core/src/span.rs`). Both indexes of a store have one schema, so the traces index gets the fields too and never fills them.

### 2.1 New fields (all on span documents)

| Field | Tantivy options | Value |
|---|---|---|
| `p_in`, `p_out` | `u64`, `FAST` (a column with many values) | The numbers of the span's own pieces of this text, as runs: `first number << 8 \| (count - 1)`. In the order of the text |
| `o_in`, `o_out` | `u64`, `FAST` | For each own piece: `end position << 1 \| gap`. End: the position after its last one, in the index. Gap: pointer pieces come between it and the next own piece |
| `r_in`, `r_out` | `u64`, `FAST` | The recipe: all pieces of the text in order, as runs (same coding) |
| `r_in_end`, `r_out_end` | text, `STORED` only | The end bytes |
| `r_piece` | `u64`, `NumericOptions::default().set_indexed()` (terms, no fieldnorms, no column) | One term for each pointer piece, once |
| `w_in`, `w_out` | text, indexed `IndexRecordOption::Basic`, no fieldnorms, tokenizer `whitespace` (Tantivy built-in), not stored | The words of the pointer pieces that the span's own text of this field does not have, each once |

- `p_in` and `p_out` replace `p_first` of the bench. The bench had "the number of the first own piece; the others follow". After an `upsert` the own numbers are old ones and new ones (section 4), so they are listed. For a span that was never replaced it is one value for each text. The search code of the bench needs one change for it: `Table::num` in `bench/magpie/src/pieces/stay.rs` reads the runs.
- `INDEXED` as a flag would turn fieldnorms on (1 byte per document, AGENTS.md). `set_indexed()` does not.
- A merge keeps the order of the values of a number column (tested in F48: 181 segments to 19).

### 2.2 Changed: `input` and `output`

- Same options as today: stored, indexed with counts and positions, no fieldnorms, tokenizer `magpie`.
- New: a text that is cut has **several values**: one for each own piece, and an empty value for each gap. A text that is empty has **no value** (today: an empty value). `has_input` and `has_output` still say if the span has a text.
- New: the analyzer registered under the name `magpie` is the one of the bench (`stay_analyzer`, `Glue`). It differs from today's in three things:
  - every word has length 0 in positions, so the next value starts right after the last word. Read in Tantivy 0.27, `src/postings/postings_writer.rs`, `index_text`: the next value starts at `max(start + position_length) + POSITION_GAP`, and `POSITION_GAP` is 1;
  - a value that ends with a word too long to index (256 bytes or more) gets an end mark (U+0002) at its last position, so the next value does not start too early;
  - an empty value is one gap mark (U+0003), 4,095 positions long.
- The three marks cannot come from text: the tokenizer makes words from letters, digits and marks of scripts only.
- **A query must tokenize with the plain analyzer** (`tokenizer::analyzer()`), not with the analyzer of the field. Today `Store::tokenize` (`query.rs`) takes `tokenizer_for_field(input)`. With the new analyzer a query that ends with a long word would get an end mark as a word.
- **A phrase of 4,096 positions or more is refused** (`InvalidQuery`). It could match across a gap. This is a new limit of the API: it goes into the three READMEs.

### 2.3 Not changed

- `error`: not cut. It stays one value.
- `attributes`, `events`: not cut.
- `started_at`, `trace_num`, `trace_id`, `span_id` and every other span field.
- No new document type. **The span index still holds spans only.** So `AllQuery` in `Store::build`, `Store::span_count` (`num_docs`), `rollup::Taken`, the counts of `drop_inner` and `delete_inner` stay right with no change.

### 2.4 Bytes per data set (measured, step 1d)

Percent of the raw bytes. Source: `results/pieces-1d-TABLES.md`, section 2, last table. Built with zstd 3 and 16 KB blocks.

| Data set | Piece tables (`o_in`, `o_out`, `p_first`) | `r_piece` | Recipes | Words fields | Marks | All new fields | Whole store: today to step 1d (zstd 9, 1 MB) |
|---|---|---|---|---|---|---|---|
| `heavy` | 0.04 | 0.19 | 0.05 | 6.59 | 0.00 | 6.87 | 0.424 to 0.243 |
| `small` | 0.29 | 0.39 | 0.38 | 5.52 | 0.00 | 6.58 | 0.457 to 0.430 |
| `real-swe-smith` | 0.19 | 0.26 | 0.15 | 1.55 | 0.00 | 2.15 | 0.332 to 0.291 |
| `real-wildchat` | 0.28 | 0.23 | 0.20 | 2.27 | 0.00 | 2.99 | 0.618 to 0.604 |
| `real-lmcache-new` | 0.22 | 0.21 | 0.15 | 1.55 | 0.00 | 2.14 | 0.373 to 0.342 |
| `real-lmcache` | 0.02 | 0.11 | 0.08 | 1.27 | 0.00 | 1.49 | 0.268 to 0.041 |
| `real-swe-smith`, full history | 0.02 | 0.12 | 0.12 | 1.61 | 0.00 | 1.88 | 0.247 to 0.050 |

- `p_in` + `p_out` in place of `p_first`: **not measured**. Estimate: one value for each cut text in place of one for each span with a cut text, so at most as many values again as `p_first` has. `p_first` is a part of the first column. To measure in build step 2 with `disk::parts`.
- The schema in `meta.json` grows by 11 fields. Today it has about 100 fields in about 24 KB (AGENTS.md; `grep -c "pub const [A-Z_]*: &str" crates/core/src/span.rs` gives 100). Estimate: about 2.6 KB more in each `meta.json` and each S3 manifest.

### 2.5 Old stores and the option

- A store of schema 9 is refused at `open` (`payload_seq`, `check_schema` in `store.rs`), as every older schema is today. The way up is the one that exists: `export` with the old build, `magpie-server import` with the new one (D45, D53).
- `Options::pieces: bool`, default **false**. It says if this writer makes pointers. It is not part of the file format (like the block size, D69): a store can hold spans of both kinds, and it opens with either value.
- Reads, searches, deletes and the upsert rule of section 4 **always** handle pieces that are there, also with the option off.
- The commit payload (`CommitInfo` in `store.rs`) gets `next_piece: u64` with `#[serde(default)]`: the number the next new piece gets. `payload()` writes it in every commit of both indexes; `open` reads it from the span index, as `span_sizes` does. Numbers are never used again, also after a delete. A crash loses only numbers of pieces that were never committed.

## 3. The write path

### 3.1 `Store::add`, the mask, the cost: no change

`Store::add` (`store.rs`): `normalize`, `settle_cost`, the mask (`Mask::span`), then the log record, then `prepare_spans`. The cut comes after all of this. So a piece only ever holds masked text, and the hash of a piece is a hash of masked text. D77 holds with no new code.

### 3.2 Two threads: what moves

Today `prepare_spans` builds the whole Tantivy document on the caller's thread (`Fields::to_doc`), and `Writer::apply` only adds the trace number. With pieces the text fields depend on the table of the trace, which only the writer thread has. So:

| Where | Today | With `pieces` on |
|---|---|---|
| Caller's thread, `prepare_spans` | validate, `SpanFact::of`, `to_doc` | The same, but `to_doc` leaves out a text of 256 bytes or more. For such a text: one pass of the tokenizer, the cut by content (rules 1, 3, 4), a hash of each piece. Sent to the writer: the text, and for each piece its byte range and hash |
| Writer thread, `Writer::apply` | number the trace, the delete of an `upsert`, `add_document` | Also: rule 2 of the cut (a known end piece changes the cuts after it; only those pieces are hashed again), the look-up of each piece in the table, the values of `input` / `output`, the recipe, `r_piece`, and for a text with a pointer one more tokenizer pass for W |
| Tantivy's indexing thread | tokenizes and indexes all text | tokenizes and indexes own text and W only |

- With the option off, `prepare_spans` and `apply` run today's code. Nothing moves.
- The gear hash looks back 32 bytes only, and the content wants a cut only from 256 bytes after the start of a piece. So the places where the content wants a cut do not depend on where the piece before started. The caller's thread can find them all in one pass.
- **Risk, not measured.** The writer thread is one thread. F55 showed that a wall time shows only the slower thread of a pipeline. The load must be timed on all seven data sets (section 10, step 4). If the writer thread is the slow one: move the W pass to the caller's thread and count its bytes in the queue.
- The hash: 128 bits from two SipHash values with keys made at `open` (`RandomState`, the standard library; no new dependency). The hash is in memory only, so the keys need not be stored, and nobody who sends text knows them.

### 3.3 The write log: the whole span, as today

**Decision: a log record holds the whole text.** `Op::Spans` and `OpRef::Spans` in `wal.rs` do not change.

- A record is made on the caller's thread before the write is in the queue. Which pieces are pointers is known only on the writer thread, later.
- A record with pointers would name pieces of spans that are not committed. After a crash those owners are gone; the replay would need the records in order and the numbers again. A record with the whole text needs nothing.
- `Span` refuses unknown JSON fields, and old records must stay readable (D25). No new field, no risk.
- The price: the log saves no bytes. A log file lives until the commit after it.

**Replay** (`Store::open`): each record goes through `prepare_spans` and `Writer::apply`, as a new write. The tables are empty at `open`, so the first spans of each trace take the miss path (3.6). The piece numbers of a replay differ from those of the run that crashed. That run's pieces were never committed, so nothing names them.

### 3.4 `Facts`, the table, and `Running`

- `Running` (`trace.rs`) and the summary hold no text but the two previews. The previews come from the whole span on the caller's thread (`SpanFact::of`, `kept`). **No change** (D67, D71).
- `SpanFact` gets `own`: the runs of the numbers of the span's own pieces (none for most short spans). With it the writer knows what an old version owned, with one look-up by span id, also in a big trace (`Big::places`). `FactColumns::fact` fills it from the columns `p_in` and `p_out`, so facts read back from the index have it too.
- `Facts` gets `pieces`: the table of the trace. Per hour: hash to (number, "some span points to it"). And the end pieces of rule 2: first 16 bytes to (length, hash, positions), at most 8 for each key.
- While a trace has uncommitted spans, its table is in `PendingTrace`. `apply` takes it from the cached `Facts` at the first touch. The commit puts it back with the facts (`commit_inner`, where `now` goes into `cache.put`).
- A piece of a span that is not committed can be pointed to at once: owner and pointer go into the same Tantivy commit.
- **The flag "points"** is set when a span other than the owner takes the piece as a pointer. It is never cleared. It only says "look in the index" (section 4.3).

**The one rule of the table: every entry names a piece whose owner is live after the next commit.** An entry that breaks it makes a pointer to nothing. The places that remove entries:

| Event | Code | What happens to the table |
|---|---|---|
| `upsert` of an owner | `apply` | Entries of the pieces the new version does not own again go (section 4) |
| `delete_trace` | `apply`, `Prepared::DeleteTrace` | The pending trace is made new (`reset`). **New:** the table in the cache must not be taken after a reset |
| `delete_traces` | `delete_inner`: `cache.forget_nums` | Goes with the facts. No change |
| `drop_before` | `drop_inner`: `cache.forget_before` | Goes with the facts of every trace that starts before the cutoff. No change |
| A commit fails | `Writer::forget` | The whole cache goes. No change |
| `open`, `repair`, replay | | Tables are empty |

### 3.5 The piece numbers of a new span

One counter, `Writer::next_piece`. The new pieces of a span get numbers that follow each other, the input first. So a new span has one run in `p_in` and one in `p_out`.

### 3.6 A miss: the table is not there

When: after `open`; a trace that left the cache (`FactCache::shrink`); a trace with more spans than `trace_cache_spans`; an hour over the limit of section 8.

- **A span written with `write`**, or an `upsert` of a span that is surely new (today's test in `apply`: the trace is new, or it is in the cache without this span id): cut against an empty table. Every piece is new. Costs space, never a wrong text.
- **An `upsert` of a span that the index may hold**: the writer must know what the old version owns. Section 4.4. This read is **always** done, also with the option off.
- The table is **not** built again from the whole trace. Every entry in a part table is still true, so a part table is safe. What it costs: after a restart, the spans of a trace that goes on store their repeats once more. **OPEN**: how many bytes (section 11, question 3).

### 3.7 Commits, `repair`, crash

- Everything about pieces is in the span index, and one store commit is one Tantivy commit of the span index. So owner, pointers, the delete of an old version and an adoption are all there or all not there.
- The traces index holds nothing about pieces. `Undo`, `repair`, `finish_drop`, `finish_delete`, `finish_spans` need no new case. (`payload()` gets `next_piece`; every caller passes it.)
- `finish_drop` deletes `started_at < cutoff`: owner and pointers have one hour, the cutoff is a whole hour. `finish_delete` deletes by trace number: whole traces.
- Test: `crash_between_the_two_commits` (`tests/smoke.rs`) with long texts that repeat.

### 3.8 `max_queued_bytes` and the merge limit

| Count | Today | With pieces | Why |
|---|---|---|---|
| Queue (`prepare_spans`: text + error + 4,096 per span) | full text | **no change**, plus 24 bytes per piece | The queued write holds the whole text until the writer thread takes it |
| `uncommitted_bytes` (`apply`: text + `FACT_BYTES` + previews) | full text | **own text + W bytes** + `FACT_BYTES` + previews | Only that is handed to Tantivy. With the full text a load of history-heavy traces would commit about 15 to 18 times too often (estimate: 93.6% and 94.5% of their text is pointers, `results/pieces-1d-TABLES.md` section 3; the same kind of error as F21, D22) |
| `Writer::text_bytes` (the merge limit, D42) | full text | **no change** | Then a segment is finished at the same number of spans as today. The number of segments for a load is today's; each is smaller in bytes. A search pays per segment, so this keeps today's search cost. To check: `magpie-scale segments` on 10 M spans |

### 3.9 The import

`magpie-server import` writes with `upsert`, one indexing thread, in time order (D53). So does the server for OTLP (`crates/server/src/lib.rs`: `store.upsert(spans)`). **`upsert` is the main write path of the product**, not a side case.

- New traces: `PendingTrace::new` is set, no old version, no read. As today.
- An import that is run again over a store: each span has an old version. Most own a piece that a later span points to. Each such `upsert` reads the stored text of its old version (4.4). In time order these reads should follow the order of the doc store, so that a block is unpacked once. **Not measured**: `bench/import/run.sh` two times on one store, with a count of the stored documents read.
- With one indexing thread and time order, an owner comes before its pointers in the same or an older segment.

### 3.10 Merges

- A recipe holds numbers of the store, never document numbers of a segment. A merge changes nothing that a recipe says.
- Owner and pointer can be in two segments, for ever. Every reader finds an owner by the term `trace_id` in each segment that covers the hour (the time range is in the header of the `started_at` column). Checked in the bench with one segment for each span (`results/pieces-1d-TABLES.md` section 7, run b).
- `CappedMerges` (`merge.rs`) needs to know nothing. It counts documents and reads `started_at`. All documents are spans.
- A span that is written again by an adoption lands in the newest segment with its old time. An `upsert` of an old span does the same today.

## 4. Upsert, delete, drop

### 4.1 The proposal, checked against the code: where it breaks

| # | The proposal said | What the code says | What this design does |
|---|---|---|---|
| 1 | Owner and pointers have one hour | An `upsert` can change `started_at`. The new version is then in another hour. A drop between the two hours removes the owner and keeps the pointers | The new version owns again only in the same hour. Else every old piece is "lost" (4.3) |
| 2 | A lost table: "more space, never a wrong text" | False for an `upsert` of an owner. New numbers for the new version, the old document is deleted, the pointers name nothing | The old version's own pieces are read from the index when the memory does not have them (4.4) |
| 3 | A holder document, in a field of its own | The span index holds spans only: `AllQuery` and the time range in `Store::build`, `span_count`, `rollup::Taken` over `ByNum` (it counts every matching document as a span: a holder would take one span from a saved-sum row with no kind), the counts of `drop_inner`. And `delete_trace` deletes by the term `trace_id`, which a holder must not have | No holder. Adoption (4.3) |
| 4 | The holder keeps the piece | The bytes of the piece are in the old version's document. If that was written in this commit, Tantivy has it in its buffer: it cannot be read. The new version does not have the bytes | Commit first, then read (4.3) |
| 5 | Ask: does a term `r_piece = N` exist in the segments and in the pending spans | The segments still show pointers that this commit replaced, and cannot show the pending ones | A flag in the table says "look"; the look is at the index after a commit (4.3) |
| 6 | (not said) | `delete_trace` in a commit leaves the trace's table in the cache until the commit | The table is not taken after a reset (3.4) |
| 7 | (not said) | `write` can store one span id two times. An `upsert` deletes all copies | "The old version" is every copy; the old own pieces are those of all copies |
| 8 | Own numbers that need not follow | `p_first` of the bench is one number | `p_in`, `p_out` as runs (2.1) |
| 9 | (not said) | The document is built on the caller's thread | Section 3.2 |
| 10 | (not said) | The bench finds an owner in a sorted list of all owners of the index (`read_back` in `stay.rs`), made once | The store finds it among the spans of the trace (5.1) |
| 11 | (not said) | With the option off, an `upsert` can still replace an owner | The upsert rule runs always (2.5) |
| 12 | The hash table in `Facts`, about 50 bytes per piece | Fits: `Facts` lives and dies with the cache entry of the trace | Kept, with a limit per trace (section 8) |

### 4.2 The rule (C, kept)

For an `upsert` of span S, in `Writer::apply`:

1. **The old own pieces.** Every copy of S that is live: the ones written since the last commit (`p.facts`) and the ones in the index (the facts in the cache, or 4.4). Their own pieces are the set **O**, each with the hour of its copy.
2. **Cut the new version** against the table of its trace and its hour. For each piece:
   - its number is in O, with the same hour: the new version **owns it again, with the old number** (the first time it comes in the text; later times in the same span are pointers to itself, as in the bench);
   - the table knows it and it is not in O: a pointer;
   - the table does not know it: a new piece, a new number.
3. **Lost** = O minus the pieces owned again. If the hour changed, all of O is lost. Their table entries go.
4. For each lost piece: section 4.3.
5. The delete of the old copies and the add of the new document: as today (`delete_query` on trace id and span id, then `add_document`).

Why C is right for the common case: a span written at its start and again at its end has the same input. All of O is owned again. No read, no pointer changes, the words and positions of the pointers' search stay true.

### 4.3 A lost piece: adoption (in place of A)

A lost piece that nothing points to dies with the old document. That is the common case of a span that grows (a stream): its last piece changes at each write, and nothing has named it.

How the writer knows:

- The entry was in the table since the piece was made, and its flag "points" is not set: **nothing points to it.** No work. (A pointer is only ever made from a table entry, and an entry never goes in the middle of a commit: section 8.)
- Else (the flag is set, the entry came from the index, or there is no entry): **look in the index.**

The look, and the repair:

1. **Commit first**, if the trace has spans that are not committed. After it every span is in the index and can be read. This is a commit in the middle of a batch. It is safe: only `upsert` batches come here, and a batch of upserts applied two times gives the same store (the commit keeps the log record of the batch, because `applied_seq` is still the record before it).
2. For each lost piece N: the live documents with the term `r_piece = N`, without the copies of S. None: nothing to do.
3. Pick the span that points to most of the lost pieces: the **adopter**. Read all its copies whole (the read path of section 5; the old document of S is still live in the last commit).
4. **Write the adopter again** (`Writer::rewrite_span`, new): the same span, cut with "own these numbers": the lost pieces it has become its own pieces, **with their old numbers**. Its document is deleted and added like an `upsert`. Its facts are the same, so the summary and the saved sums do not move.
5. Repeat 3 and 4 until every lost piece that a live span names has an owner.
6. Then the new version of S is applied (4.2).

After the commit: the old S is gone, the new S is there, the adopter owns the pieces. Every other pointer still names the same number, and its owner is in the same trace and hour (the adopter was a pointer, so it is in the hour of the pieces).

- One mechanism for "the new version lost a piece" and for "the new version moved to another hour".
- No new field, no new document type, no change of the search: the index only ever has own pieces and pointers.
- The cost: one commit, some reads, one or a few spans written again. It is rare by design, and it is counted (`testing::WORK` gets "adoptions" and "commits forced by an upsert"). Stop rule in section 10.
- The alternative if it is not rare: keep the bytes of pending pieces that are pointed to in the table (they are in the pointer's text when it comes), so no commit is needed. More memory. Not built first.

### 4.4 The old version from the index

For an `upsert` of a span that the index may hold, when the memory does not know its old version: the trace is not in the cache, or the cache has the numbers of its own pieces and the table no longer has their hashes.

A store that never made a piece (`next_piece` is 0) skips all of this: an `upsert` then does today's work and nothing more.

1. Find the live copies: the terms `trace_id` and `span_id`, on the searcher of the last commit. (The same two terms the delete uses today.)
2. Read `started_at`, `p_in`, `p_out` from the columns. No own piece: done.
3. Else read the stored text of the copy (one stored document; its block is unpacked) and hash its own pieces. They go into the table, with "look in the index" as their flag.
4. Go on with 4.2.

Count it: a new `testing::WORK` counter "stored spans read for an upsert".

### 4.5 Every case

| Case | What is written | What stays true |
|---|---|---|
| Owner replaced, the new version still has the piece (same hour) | Old document deleted, new one added with the piece as own, **same number** | Every pointer names a live owner in its trace and hour. No other span is touched |
| Owner replaced, the new version lost the piece, nothing points to it | The same; the table entry goes | No pointer names it. Its bytes leave the files with the next merge of that segment, or with a purge |
| Owner replaced, the new version lost the piece, a span points to it | A commit if needed; the adopter is written again as the owner; then the new version | The number stays. Its owner is the adopter |
| Owner replaced, the new version starts in another hour | As the row above, for every old piece that a span names. The new version is cut in its new hour | Owner and pointers have one hour, also after it |
| A pointer span replaced | Old document deleted, new one added. It is cut again: pointers where the table knows the piece | The owner may now have no pointer. Harmless: its text is its own |
| Owner deleted by `delete_trace` (in a normal commit) | `delete_term(trace_id)`: every span of the trace, also those written before it in this commit. The table is made new | Owner and pointers go together. A span written after it starts the trace again with new pieces |
| Owner deleted by `delete_traces` (D46) | The commit before it, then `ByNum`: every document with the trace number | Whole traces. No code change. `finish_delete` after a crash: the same query |
| A drop by hour that cuts a trace in two hours (D40) | `started_at < cutoff`. The spans of the later hour stay | A span of the later hour never points to a piece of the earlier hour. The summary is made again from the spans left, as today |
| A span written twice in one commit, with `upsert` | The first document is added, then deleted by the second write's delete (Tantivy applies a delete to every document with a lower operation number). The second owns the first's pieces again | The table says who owns what at each step. The first document was never visible |
| A span written twice with `write` (two copies) | Two documents. The second finds the first's pieces in the table: its pieces are pointers to the first copy | A later `upsert` replaces both: O is the own pieces of both |
| A crash between the two commits | The span index is at its last commit. `repair` takes the traces commit back | The span index alone holds the pieces, and one of its commits is whole |
| A crash in a forced commit (4.3, step 1) | As any commit | The log still has the batch. It is applied again as a whole |
| Replay | The records in order, as new writes. Tables start empty | Misses cost space (3.6). An `upsert` of an owner reads its old version (4.4) |
| The option is off, an `upsert` replaces an owner | The new version is not cut. All of O is lost: 4.3 | No pointer names a dead piece |
| A purge (`purge_deleted`) | Segments with dead documents are written again | A dead owner's text leaves the files. A piece that was adopted is in the adopter's document |

## 5. The read path

### 5.1 One helper

`from_doc` (`span.rs`) takes the first value of `input` and `output`. New: a helper that gives the texts of one document, with its columns:

- No recipe: the one value, as today.
- A recipe: for each piece in order: an own piece is a value of this document (`p_in` says which numbers, the values are in the same order); a pointer comes from its owner. Then the end bytes.
- **Finding an owner**: the term `trace_id` gives the documents of the trace in each segment whose time range covers the hour. For each, the runs of `p_in` and `p_out` say if it owns the number. A document that is deleted is skipped.
- A piece that no live document owns is an **error** ("the store is damaged"), never a shorter text.

### 5.2 Each read call

| Call | Today | With pieces | Extra reads |
|---|---|---|---|
| `get_trace` (`query.rs`) | every stored document of the trace, in doc store order | The same documents. Every owner is one of them: first all own pieces by number, then the texts | **None.** Fewer bytes to unpack where text repeats |
| `get_span` (`export.rs`) | one stored document, no block kept | The document and its owners, in doc store order, with a block cache for the call | Other documents per span, **measured** (`results/pieces-1d-TABLES.md` section 4): median 0 on five data sets, 2 on the two with whole histories; 99th percentile 1 to 19, and 65 and 90; mean 0.19 to 13.76 |
| `trace_spans` | columns, and the parent id from the start of the stored document (`ParentOf`) | **No change.** The new stored fields come after the parent id in `to_doc` order | None |
| `export` | spans in time order, one segment open at a time when segments follow time | Each line needs the whole text. A cache of own pieces by number, with a limit in bytes (64 MB to start). **A segment must stay open until the export has passed the last hour it covers**, not only its last span: an owner can be in it | The owners of each span, once for each trace and hour while they are in the cache. Not measured |
| `search_query` with `preview_chars` | one stored document per row, in doc store order (D73) | The first characters of a text. If the first piece is a pointer: its owner's document too | **At most one more document per row for each text. OPEN: the blocks unpacked** (below) |
| `find_traces`, `find_sessions`, `get_session` with previews | from the summaries, no stored span (D71) | **No change**: the previews are made from the whole span at write time (`SpanFact::of`) | None |
| The writer's `stored_texts` (`commit_inner`: a preview of an old span that the writer does not remember) | one stored document | As `search_query` | At most one more document per text. Counted today by `testing::WORK[7]` |

**The page of search results with previews.** Today 2.9 to 6.2 ms for 50 rows, one block per row (D74). With pieces a row whose text starts with a pointer reads the owner's block too. On traces with whole histories that is most rows. AGENTS.md: no read of a stored span is added to a list without a count of the blocks it unpacks. So:
- count it in build step 3 with the test `disk::page` (stored spans read, MB unpacked) on `real-lmcache` and `heavy`;
- **stop rule**: more than 2 times today's MB unpacked for the page, then the span keeps the first 200 characters of a text that starts with a pointer, in a stored field of its own. That costs bytes: at most 200 characters for each text with a pointer (339,030 such texts on `small`: `results/pieces-1d-TABLES.md` section 3), an upper estimate of 6% of the raw bytes of `small` before compression. So it is not in the first build.

**Where a block cache or a read order is needed.**
- `get_span` and the page: read the owners in doc store order, with a store reader that keeps a few blocks (`doc_cache_blocks` gives 4 blocks of 1 MB per segment, D70).
- `get_trace` and `export`: per trace, own pieces first. With one indexing thread the owners of one trace and hour were written close together, so they share blocks. Not measured.

## 6. Search

`Store::build` (`query.rs`) makes one Tantivy query that gives span documents. That stays. So everything that takes this query does not change.

| Query | Today | With pieces | Changes? |
|---|---|---|---|
| One word | `input:w OR output:w` | `input:w OR output:w OR w_in:w OR w_out:w` | Four lists. **Measured** (F54): the list at 0.98 to 1.13 of today's time; the count of a rare word 1.5 to 1.8 times (both under 0.02 ms). Counted steps: exactly today's |
| Two words (`words`) | each part "in input or output", AND | each part over the four fields, AND | **Measured**: 0.98 to 1.13 |
| A phrase | `PhraseQuery` on `input`, `output` | The plain phrase query (every match inside one run of own pieces, and every text that is not cut) OR the search of the pointers | **From step 1e.** See 6.1 |
| `contains`, one piece of letters | `RegexQuery` on the word lists of 2 fields | on 4 fields | **Measured** (F54, "letters inside a word"): 1.24 to 1.90 of today's time |
| `prefix`, one word | the same | the same | Not in the bench. Same code path as the row above |
| `contains` and `prefix` with several pieces | `RegexPhraseQuery` | the plain query OR the search of the pointers, with patterns | **Not in the bench (F54 limits). OPEN.** It must be built and checked by the model test (`INSIDE_KINDS`) |
| The 16,384 word limit (`MAX_WORDS`) | per segment and field | The words of a segment's spans are in `input` and `w_in` of that same segment. The limit of the plain query is today's. The test `inside_a_word_limit` must still pass | The limit inside the pointer search: from step 1e |
| `errorText` | field `error` | **No change** (not cut). In `build` the words fields belong to `input` and `output` only: the fields are named once, in the loop (F39) | No |
| `kind`, `model`, `name`, tags, attributes, time, `rootOnly`, `hasError` | term queries on spans | **No change.** The index has spans only | No |
| `not`, an empty filter | `AllQuery` | **No change** | No |
| `find_traces` with span conditions, the joins by trace number | `Plan::Spans` runs the span query and collects `trace_num` | **No change**: a text condition is still a query that gives spans | No |
| Saved facts on summaries, saved sums | no text | **No change** | No |
| A count | `Count` over the query | The same | The times above |
| A list with early stop (D36) | segments from the newest on | The same collector. The search of the pointers for one segment also reads the segments that share an hour with it (the owners) | With segments in time order: the neighbours only. From step 1e |
| Aggregates with a text filter | `GroupSum` over the query | The same | No |
| `export`, `delete_traces` with a filter | the query of `build` | The same. A text condition never goes into `delete_query` (it gets no searcher); today none does: `delete_traces` runs the filter first and deletes by number | No |

### 6.1 The phrase search over pointers: from step 1e

**Step 1e is done (F57, D83).** The search is the one of `bench/magpie/src/pieces/one.rs`, and the index gets one more part, the stitches: for each seam of a text (two pieces that follow each other in the recipe and are not neighbours in the own text of one span) the words of the 8 positions before and after it, with positions, not stored, in two more fields (`x_in`, `x_out`; not in schema 10: build step 3 adds them). Timed: phrase kinds at 0.10 to 1.44 times today for the list. What is open for the store: the size of a stitch and the rule "which repeat becomes a pointer" (`small` is 0.5 points larger than today with 8 positions; bench step 1f), the reader state per segment and its upkeep at a commit (described in F57, not built), the count of one word, `contains` with several pieces, deletes and `upsert`. The text below is from before step 1e:

- **The shape of step 1d** (`bench/magpie/src/pieces/stay.rs`): read the rarest word of the phrase with its positions in the owners' text; map each place to a piece with `o_in` / `o_out`; say what the piece is for the phrase (it has it inside, it ends with its start, it starts with its end, it lies inside); find the neighbours among the spans of the trace; then the spans that point there, by the term `r_piece`, with a test of neighbours in the recipe.
- **Measured (F54), the list, time with step 1d / time today:** a phrase that is in the data: 0.38 to 1.33 where each call holds the whole history; 1.5 to 9.7 on the five other data sets; one new kind ("the end of one own run and the start of the next") up to 29 times on `heavy`. Every answer right: 3,970 of 3,970.
- **The cause** is in the search, not in the index: the pointer search runs for every phrase next to the plain query, in every segment that has a pointer.
- **The rule stays**: no kind of search more than 3 times slower than today on real data. The option does not become the default before it holds.

What the store asks of step 1e:
1. One Tantivy `Query` that gives span documents, per segment, with the searcher from `EnableScoring`.
2. Own piece numbers from the runs of `p_in` / `p_out`, not from one first number.
3. Any cache of the reader ("which pieces does someone point to", "which spans to read") must be **per segment**, made when first needed, with a limit. A segment never changes; a searcher changes at every commit (each 500 ms). The two caches of the timed run of F54 were made once for the whole index and not counted.
4. Deleted documents make such a cache say "maybe" too often. That may cost time, never an answer.
5. `contains` and `prefix` with several pieces.

## 7. S3 mode and read-only stores

- **Files.** The new fields are in the same segment files. No new file kind. The manifest, the lease, the cleanup and the upload (D61 to D65) do not change. Each manifest is about 2.6 KB larger (estimate, 2.4).
- **A read-only store** (D26, `Follow`, `Pinned`) sees both indexes at one commit. Owner and pointers are in one commit of the span index, so a reader never sees a pointer without its owner. It never cuts and has no table.
- **`on_commit`** and the commit points: no change.
- **Range reads.** A read of one span can read ranges of other segments (the owners). A phrase search reads the lists of `r_piece` and four columns more. On a cold store that is more requests. **Not measured.**
- **A writer on S3** has its files on local disk: the reads of 4.3 and 4.4 are local.
- D66 (no S3 with tenants; the log stays on the writer's disk): no change.
- Tests: `S3_TESTS=require cargo test --release -p magpie-server --test s3` with `pieces` on, and `s3-planted.sh`.

## 8. Memory

| What | Bytes | Method |
|---|---|---|
| One table entry | 40 to 50 per piece | **Estimate**: a 16-byte hash, an 8-byte number, a flag, and a hash table that is 7/8 full. To measure: a test like `cache_memory` (`store.rs`) with `CACHE_LAYOUT` |
| One end piece (rule 2) | about 60 per cut text | **Estimate** from the struct (16-byte key, length, hash, positions, a list) |
| `SpanFact::own` | 16 per span, and 8 per run for a span that owns pieces | **Estimate**. Today a span is about 450 bytes in the cache (**measured**, `cache_memory`) |
| Pieces per trace | `heavy` 117, `small` 11, `real-swe-smith` 112, `real-wildchat` 7, `real-lmcache` 178, full history 131 | **Counted**: new pieces / traces in `results/pieces-1d-*.json` (`counts.traces`) and `results/pieces-1d-TABLES.md` section 3 |
| So per trace | `heavy`: about 5 to 6 KB of table next to about 6 KB of facts (14 spans). `real-lmcache`: about 7 to 9 KB next to about 28 KB (63 spans) | **Estimate**: the two rows above |

Rules:
- **The table lives and dies with the `Facts` of its trace.** No timer of its own.
- `FactCache` counts a piece as an eighth of a span against `trace_cache_spans` (500,000 by default). On `heavy` a trace then weighs about two times what it weighs today, so the cache holds half as many traces.
- **At most 65,536 pieces per trace** (about 3 MB; this replaces the "4 MB of text" rule of the first design). Over it, at the end of a commit, the table of the oldest hour goes. If one hour alone is over it, new pieces of that hour are not remembered.
- Entries go only at the end of a commit, never inside one. So "the entry was there since the piece was made" (4.3) can be trusted inside a commit.
- Losing an entry is always safe: a later repeat is stored again, and a lost piece is looked up in the index.
- The queue holds 24 bytes more per piece. The index writer holds less: own text only.
- A trace with more spans than `trace_cache_spans` is never remembered (today's rule). Its table is not either: each commit starts it empty.

## 9. The tests that make it done

### 9.1 The model test (`crates/core/tests/model.rs`)

With `pieces` on, every answer must be the answer of today: the reference (`matches`, `phrase_in`, `State`) knows nothing of pieces and **must not change**. New, after every commit and every reopen:

1. **Every text reads back equal**: `get_trace`, `get_span` and `export` against `State`.
2. **No pointer to nothing**: a test-only call lists, for every live span, each number of its recipes with its owner. Each must have exactly one live owner, in the same trace and the same hour.
3. **The words list is exact**: for each span and field, the words in `w_in` are the words of its pointer pieces minus the words of its own text (from the reference tokenizer `tokens`).

The generator must make these shapes, print how often, and fail under a floor (as for the aggregate shapes):
- long texts; a text that starts with an earlier text of the trace; the same block twice in one text; input of one span as output of another;
- a phrase inside an own run, inside a pointer piece, over two pointer pieces, from own into pointer and back, over a gap;
- an `upsert` of an owner with the same text; with a changed middle; with a lost piece that a span names (adoption); with a new `started_at` in another hour;
- an `upsert` of an owner in the same commit as its pointers, and in a later commit;
- a span id written twice with `write`, then `upsert`;
- `delete_trace` and then new spans of the same trace in one commit;
- a trace over two hours with the same text in both; a drop that cuts it;
- a reopen between an owner and its pointers (the miss path);
- big traces (`testing::BIG_TRACE_SPANS` at 1, 6, 256, by seed);
- pair scripts, Han and JSON escapes next to a cut (the shapes of `tests/languages.rs`).

**Reference copies that change** (AGENTS.md): none of the rules of `summarize`, `text_sources`, `matches`, `phrase_in`, `settle_cost` move. Three things do: the generator (`Gen::long_text`, `Gen::mutate`, `Gen::aim_text`) for the shapes above; `tokens` is now also the reference for the words list; and `stress/src/main.rs` (`gen_span`, `text`, `crash_ops`) needs long texts that repeat. The cut rule gets no second copy: the model test checks it from the outside (texts and answers).

### 9.2 The crash test

`cargo run --release -p magpie-stress -- crash --durability disk --n 20 --tag pieces-disk`, and `--durability os`, and with `--big-from 2`. With `pieces` on, long texts that repeat, upserts of owners, and the adoption case. `Model` in `stress/src/main.rs` already checks every span after each kill; it reads whole texts, so a pointer to nothing fails it. Take the status from the command and read the result file (AGENTS.md).

One new kill point: `testing::ABORT_IN_FORCED_COMMIT`, in the commit of 4.3.

### 9.3 Planted bugs

Each must fail a test. The file: `results/planted-bugs-anu72.jsonl`. After any change of the generator, plant them again.

| # | Bug | Must be caught by |
|---|---|---|
| 1 | The new version of an owner gets new numbers for the pieces it still has | model: no pointer to nothing |
| 2 | A lost piece that a span names is not adopted | model |
| 3 | The flag "points" is not set for a pointer of the same commit | model |
| 4 | An owner that moves to another hour owns its pieces again | model, with a drop |
| 5 | The table outlives `delete_trace` | model |
| 6 | The old version is not read on a miss (the proposal's rule) | model with a reopen; crash test |
| 7 | Only the first copy of a span id counts as the old version | model |
| 8 | The forced commit is left out | model (an owner and its pointers in one commit) |
| 9 | The table is per trace, not per hour | model, with a drop |
| 10 | A table entry goes in the middle of a commit | model with a small limit |
| 11 | The second batch half is not applied again after a kill in the forced commit | crash test |
| 12 | `uncommitted_bytes` counts nothing | a test of the commit count |
| 13 | The query is tokenized with the analyzer of the field | a unit test: a query that ends with a long word |
| 14 | No gap between two own runs | model (a phrase over a gap) |
| 15 | The words list has all words, or only those of the first pointer | model check 3 |
| 16 | The export closes a segment before its hour is passed | `tests/export.rs` with two segments in one hour |
| 17 | A read takes a deleted document as the owner | model, after an `upsert` with no merge |
| 18 | `next_piece` starts at 0 after a reopen | model with a reopen |
| 19 | The adopter gets new numbers | model |
| 20 | With the option off, an `upsert` of an owner does nothing for its pointers | a test that turns the option off on a store with pieces |

The 27 bugs of step 1d (`results/pieces-planted-bugs-step1d.jsonl`) are planted again where their rule is in the store's code (the cutter, the positions, the words list, the search).

### 9.4 The privacy test

`the_bytes_are_gone_after_a_purge` (`crates/core/tests/delete.rs`): a raw search of every file for the middle of a secret. New cases, each with `pieces` on:

1. The secret is in a long text of a deleted trace, in an own piece.
2. The secret is in a piece that other spans of the same trace point to (owner and pointers go together).
3. The secret is at a cut (in two pieces).
4. The secret was in a piece of an old version that an `upsert` lost and nothing named.
5. The secret was in a piece that was **adopted**, and then the trace is deleted: the adopter's document goes too.
6. The secret is a word that is only in a words field (`w_in`) of a span of the deleted trace: it must leave the word lists.

Secrets by the rule of AGENTS.md: fixed letters, no four letters twice (`unique`, `holding`). After the delete, `purge_deleted` must return `segments_with_deleted` 0, and no file holds the middle of any secret.

A piece is never shared between traces, so no case "another trace still needs it" exists.

### 9.5 The masking test (ANU-46)

`nothing_private_reaches_the_store` (`crates/core/tests/mask.rs`) with `pieces` on and private values in long texts that repeat: in an own piece, in a pointer piece, at a cut, and in the words list. No file of the store, the log included, holds the original. The planted bugs of `results/planted-bugs-anu46.jsonl` again. One new planted bug: the cut runs before the mask.

### 9.6 The others

- `testdata/query-examples.json` through Node, Python and the server with `pieces` on.
- `bench/magpie/run.sh dev zstd9-b1048576` and `... live` with `pieces` on: the 8 checks and Q12 to Q23.
- `tests/previews.rs`: the previews are equal with `pieces` on; `a_page_of_50_rows_reads_no_stored_span` still passes.
- `tests/export.rs`: the round trip, with pieces on in both stores.
- `magpie-stress bigtrace` and `bigtrace-work`: the writer's work per batch must not grow with the trace.
- S3: section 7.

## 10. The build order

Each step ends with all tests green and `Options::pieces` off by default. A timed run is on a quiet machine, on AC power, back to back with the step before (AGENTS.md, rule 2).

**Step 0. Bench step 1e** (another agent, bench only). The phrase search. **Done (F57, D83): the stop rule does not fire; the worst phrase kind on real data is 1.49 times today.** **Stop rule**: a phrase that is in the data more than 3 times slower than today on a real data set after 1e: the option stays off for ever where search matters, and step 3 still builds it as an option for stores where size matters more.

**Step 1. The format, with nothing in it.**
- Schema 10: the 11 fields. The new analyzer. No value for an empty text. `next_piece` in the payload. Queries tokenize with the plain analyzer. The phrase limit of 4,096 positions. The read helper that takes many values.
- Nothing is cut.
- Tests: all of today's. Planted bugs 13 and 18.
- Timed: `bench/magpie/run.sh small zstd9-b1048576` and `heavy`, against `main`.
- **Stop rule**: a load or a query more than 5% slower, or a store more than 0.1 point larger: find the cause before step 2.
- **Built (F56).** The store is 0.0004 points larger on `small` (inside the difference of two loads of one build). The times are not measured yet. Four things differ from this text:
  1. `internals::schema()` still gives the schema WITHOUT the 11 fields. The bench adds fields of its own with the same names, and a name twice is a panic in Tantivy. `internals::store_schema()` is the whole schema. So `Fields` has no handle for the 11 fields yet: step 2 must first make the bench use the core's schema.
  2. Planted bug 18 is caught by a test of its own (`crates/core/tests/pieces.rs`, with a test switch that uses up piece numbers), not by the model test: the model has no pieces yet.
  3. `error` has the same analyzer as `input` and `output`, so an error text that ends with a word too long to index gets the end mark too.
  4. A value with no word in it (signs only) still moves the next value one position on (Tantivy adds 1 after every value). A piece must never be such a value; rule 4 of the cut (8 positions or more) holds that for every piece but the last, and rule 1 for the last.

**Step 2. The cut, every piece own.**
- A test-only switch: long texts are cut, every piece is own, no table, no pointer. The cutter moves from the bench into the core (`internals` gives it to the bench: one copy). The documents get recipes, `p_in` and `o_in`. There is no gap, because there is no pointer.
- Proves in the real store: the positions over many values, the read path, `to_doc` on two threads.
- Tests: the model test with the switch on (answers and texts). The cutter's planted bugs.
- Measured: bytes by field (`disk::parts`): what `p_in` / `p_out` and the recipes cost with no gain.
- **Stop rule**: a text that does not read back, or an answer that differs, with a cause in Tantivy's handling of many values: stop and write it up.
- **Built (F58, D84 to D88). The stop rule did not fire:** every text reads back and every answer is today's, in the tests of F58. The times are not measured yet. What differs from this text:
  1. The switch is `testing::CUT_TEXTS` (per thread, taken at `open`), and its start value is the environment variable `MAGPIE_TESTING_CUT_TEXTS=1`, so that the stress tool, the bench and the packages reach it. It is not `Options::pieces`.
  2. Rule 2 of the cut (a known end piece) is NOT in the core: it needs the table of the trace, which comes with the pointers. The core has rules 1, 3 and 4. The bench keeps rule 2 and calls the core for the rest. So in this step the cut of a text depends on the text alone.
  3. The caller's thread does more than section 3.2 says, and the writer thread less: with no table, the caller's thread makes the values of `input` / `output`, `o_in` and the end bytes; the writer thread adds only the numbers (`p_in`, `r_in`). Step 3 moves the values to the writer thread, as 3.2 says.
  4. An `upsert` gives the new version new piece numbers. The rule of 4.2 (the same numbers again) needs the old version's numbers, and has no use before a span can point to a piece.
  5. The bench still has its own field `p_first`. The store's `p_in` and `p_out` are in the bench's schema and stay empty there. `Table::num` of the bench does not read runs yet (section 2.1 asks for it): it is needed when the store's search is built from the bench's, in step 3.
  6. The three planted bugs of the cutter have no switch in the bench any more (`PIECES_PLANT=cut-inside-word` and the two others): the cutter is in the core. A script plants them in the source (`results/anu72-step2/plant.py`) and runs the core's tests and the bench's `cut_rules`.
  7. The model test has the cut in seeds of its own (`model_cut`), not in the old seeds: the old cases keep their random numbers, so the planted bugs of the earlier tickets need no new run. Its checks 2 and 3 of section 9.1 (no pointer to nothing, the words list) have nothing to check before step 3.
  8. A text of 256 bytes or more always has a recipe, also when the cut gives one piece. A text of 4 GB or more is not cut (a word place is 32 bits in the cutter).

**Step 3. Pointers.**
- The table in `Facts`, `SpanFact::own`, the words list, the rule of 4.2, adoption (4.3), the miss path (4.4), the reset after `delete_trace`, the byte counts of 3.8, the limit of section 8, the reads through owners (section 5), the export's open segments, the search (word; phrase and `contains` from step 1e).
- Tests: all of section 9. All 20 planted bugs.
- Counted: forced commits and adoptions per 1,000 upserts in the live scenario, in `magpie-stress updates` and `soak`; stored spans read for upserts; blocks unpacked for the page with previews (5.2).
- **Stop rules**: more than 1 forced commit per 1,000 upserts in a run that is like real traffic: build the alternative of 4.3 (bytes of pending pieces in the table) before going on. The page with previews: the rule of 5.2.

**Step 4. Times and memory.** See the list below.
- **Stop rules**: a load more than 20% slower on a data set with few repeats (`real-wildchat`); a word search more than 1.2 times today's; any search kind more than 3 times today's on real data; peak memory of a load more than 25% up; "segments that cover one moment" above 1.0 on a 10 M store. Each one: the option stays off, and a FINDINGS section says why.

**Step 5. The default.** Only when every rule of step 4 holds. `docs/FINDINGS.md` gets the measured sizes and times of the real store, `PLAN.md` the decisions, `MARKET.md` its cell, `architecture.py` its box.

**What must be timed before the option can become the default** (all with `pieces` on against off, the same build, back to back):
1. The load of all seven data sets (`bench/magpie/run.sh`), and the live scenario.
2. Q1 to Q8 and Q12 to Q23, and the word, phrase and `contains` kinds of F54, **on a store** (not a throw-away index), with segments in time order.
3. The page of 50 search results with previews; `get_span`; `get_trace`; `export` of a whole store.
4. An `upsert` load: a parent at its start, its children, the parent at its end, in one commit and over several.
5. A restart in the middle of a load, then the load goes on (the miss path), with the bytes lost to it.
6. `bench/import/run.sh` once, and a second time over the same store.
7. A 10 M span run of `magpie-scale` with `segments`, `delete --user user_0` and `retention`.
8. `magpie-stress bigtrace`: one trace of 100,000 spans: `get_span`, and the writer's work per batch.
9. Peak memory of each load (`phys_footprint`, not RSS).
10. The store bytes of all seven data sets from a real store. The numbers of F54 are from a throw-away index.

## 11. Open questions and risks

| # | Question or risk | What would settle it |
|---|---|---|
| 1 | **The phrase search** is 1.5 to 10 times slower where text does not repeat (F54) | Bench step 1e. Then the same needles on a real store (step 4) |
| 2 | **How rare is adoption?** It costs a commit and a rewrite. It is rare if a new version of a span keeps its text. Not counted on real traffic | The counters of step 3 on the live scenario, on `soak`, and on one real export loaded through `magpie-server` (OTLP, so `upsert`) |
| 3 | **Bytes lost at a miss.** After a restart or an eviction, a trace that goes on stores its repeats again | Step 4, run 5. If it is more than 1 point of raw: a column with a 64-bit hash of each own piece, so the table is made again from columns. Its cost, **estimate** (8 bytes for each new piece, no compression): 0.04 to 0.05% of raw on the two history-heavy sets, 0.18% on `heavy`, 0.45 to 0.71% on the four with few repeats. It is a schema change: decide it before schema 10 is in a release |
| 4 | **The writer thread** does more work (3.2) | Step 4, run 1. A profile of the load of `real-lmcache`. If it is the slow thread: the W pass on the caller's thread |
| 5 | **A read of one span of a very big trace** looks at the `p_in` / `p_out` runs of every span of the trace in the hour to find an owner | Step 4, run 8. If `get_span` is more than 2 times today's: a term for the first number of each own run (estimate: up to 1% of raw on `small`, so only if needed), or a cache of owners per trace and hour in the reader |
| 6 | **The page with previews** reads one more block per row | Section 5.2: the count, then the rule |
| 7 | **A forced commit in the middle of a batch** is new. The proof that it is safe is "upserts applied twice give the same store" | The crash test with the new kill point; planted bug 11 |
| 8 | **`contains` and `prefix` with several pieces** over pointers are in no bench | Step 1e or step 3: built, then `INSIDE_KINDS` in the model test |
| 9 | **`indexing_threads` above 1**: owner and pointer of one commit in two segments. The bench covers it (one segment per span). The store's deletes go by operation number, so it should hold | The model test with 4 threads |
| 10 | **Positions are 32 bits.** Each gap takes 4,096. A text with more than about 500,000 gaps (over 1 GB) would run out | The writer makes no more pointers in a text once its positions pass 2^31; the rest is own. A unit test with a small limit |
| 11 | **`p_in` / `p_out` bytes** are not measured | Step 2, `disk::parts` |
| 12 | **S3 cold reads** of one span touch more ranges | Count requests for `get_span` on a cold reader on `real-lmcache`, pieces on and off |
| 13 | **Pieces shared between traces** would find up to 18 points more on real coding traces (first design, counted) | Not in this build. First a count on an export with real times. It needs a check of users on each delete |
| 14 | **A store upgrade in place** from schema 9 | Not planned. Export and import |
| 15 | The one word in most spans of `real-wildchat`: its count is 0.75 ms against 0.002 ms (F52, F54), not looked into | Run that one needle with a count of the lists read |

## 12. Decisions for PLAN.md when this is built

- The upsert rule: the new version owns its old pieces again with the same numbers, in the same hour (4.2).
- No holder document. A lost piece that a span names is adopted by one of the spans that point to it (4.3).
- The write log keeps whole spans; nothing about pieces is in the log or in the traces index (3.3, 3.7).
- The table is memory only, never needed for a right answer; the index is the truth (3.4, 4.4).
- A span lists its own piece numbers as runs (`p_in`, `p_out`); one counter of the store, kept in the commit payload (2.1, 2.5).
- `uncommitted_bytes` counts own text; the merge limit counts the full text (3.8).
- A phrase of 4,096 positions or more is refused (2.2).

## 13. Sources

- **Measured**: `results/pieces-1d-TABLES.md` (bytes, texts read back, counted steps, planted bugs), `results/pieces-time-1d-TABLES.md` (times), `results/pieces-1d-*.json` (`counts`, `raw_bytes`), `docs/FINDINGS.md` F48, F51, F52, F54, F50 (read costs), `docs/PLAN.md` D74 to D78.
- **Counted for this document**: the fields of the schema (`grep -c "pub const [A-Z_]*: &str" crates/core/src/span.rs`: 100); pieces per trace (the "new pieces" column of `results/pieces-1d-TABLES.md` section 3 divided by `counts.traces` of each `results/pieces-1d-<data>.json`).
- **Read in the code**: `crates/core/src/store.rs` (`Store::add`, `prepare_spans`, `Writer::apply`, `commit_inner`, `repair`, `drop_inner`, `finish_drop`, `Facts`, `FactCache`, `payload`), `store/delete.rs` (`delete_inner`, `finish_delete`), `trace.rs` (`SpanFact`, `FactColumns`, `committed_facts`), `span.rs` (`schema`, `to_doc`, `from_doc`), `wal.rs` (`Op`), `query.rs` (`build`, `search_query`, `get_trace`, `stored_texts`), `export.rs` (`get_span`, `trace_spans`, `Export`), `merge.rs` (`Seg::open`), `mask.rs`, `crates/server/src/lib.rs` and `import.rs` (both write with `upsert`), `bench/magpie/src/pieces.rs` and `pieces/stay.rs`, `pieces/index.rs`.
- **Read in Tantivy 0.27.0**: `src/postings/postings_writer.rs` (`index_text`, `POSITION_GAP = 1`), `src/indexer/index_writer.rs` (`delete_query` makes its weight from the schema, with no searcher), `src/tokenizer/tokenizer_manager.rs` (`whitespace` is registered by default).
- **Limits.** One machine. Nothing here is built. No time was measured for this document. The bench numbers are from throw-away indexes with 1 to 19 segments, one thread, one round. `real-lmcache` and `real-lmcache-new` hold the same runs. The adoption path, the miss path and the forced commit are designs from reading the code: no line of them has run.
