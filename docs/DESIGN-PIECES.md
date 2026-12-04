# Design: keep a repeated piece of text once, in the real store (ANU-72). Version 7, for build step 3

**Status: DESIGN of build step 3 (pointers). Gates 1 and 2 are built (F60). Change 3a-1 of gate 3a is built and timed (F62; reviewed five times, every finding closed; one case of its timed rule was over 5%: D110, closed by ANU-80 (F64, the timed run: 1.026)). Change 3a-2 of gate 3a is built and counted, not timed (F63, D111 to D119): the dirty mark and the rebuild, forced by a test hook, with every piece still own. Change 3b-1 of gate 3b is built and counted, not timed (F67, D150 to D157): the reads through owners and the scan search over spans with a pointer, against documents laid out by hand; no writer of the product makes a pointer. Change 3b-2 (the pointer writer) is built (F68, F69). Gate 3c (a text that did not change keeps its part, 3.6) is built and counted, not timed (F75, D240 to D245). Gate 4 (the fast search) is built and counted, not timed (F70, D180 to D187); its stop rule is hit for a phrase next to a trace id (D187); gate 4b, its remedy, is built (F77, D188 to D191, D195, D196); its stop rule (D193) is still hit where the key's list is long (F77, the full measure). Gate 4c, the remedy of that, is on paper (D300 to D307, PROPOSED). Gates 5 and 6 are not built. Gate 3b does not merge before ANU-82 (the tie rule for two documents of one span id: the note at the top of gate 3b).** Date: 2026-12-01. Base: `main` at `e2eccd3`. One machine.

| Step | What | Status |
|---|---|---|
| Build step 1 | The file format of schema 10, with nothing in it | **In the store** (F56, D80 to D82) |
| Build step 2 | The cut, every piece own, behind the test switch `testing::CUT_TEXTS` | **In the store**, timed (F58, D84 to D88) |
| Bench steps 1e, 1f | Stitches; one stitch for the first seam; small repeats stay own | **Measured and timed in the bench** (F57, F59, D83, D89) |
| Build step 3 | Pointers: this document | Gates 1 and 2 are **in the store** (F60, D90 to D96): schema 11, the gap of 64 with its guard, the exact scan search behind a test switch. Change 3a-1 (references into the write log, the read-back of one span, the mark `wal/DAMAGED`, the spool) is **in the store** (F62, D98 to D110), timed: the load of `heavy` with the cut on and no log is 5.3% slower, the cost of a record of the log (D110, ANU-80). Change 3a-2 (the dirty mark and the rebuild of a trace hour at the commit, forced by the test hook `testing::DIRTY`) is **in the store** (F63, D111 to D119), counted, not timed. Change 3b-1 (the reads through owners, the scan search over spans with a pointer, one batch at a time; documents with pointers made by hand for tests) is **in the store** (F67, D150 to D157), counted, not timed. Change 3b-2 (the pointer writer: `Options::pieces` is real) is **in the store** (F68, D158 to D166); its timed loads hit the stop rule (D167), the cause is found and fixed inside the writer (F69, D170 to D173), timed again: in the rule. Gate 3c (a text that did not change keeps its part) is **in the store** (F75, D240 to D245), counted, not timed. Gate 4 (the fast search) is **in the store** (F70, D180 to D187), counted, not timed: its stop rule is hit for a phrase next to a trace id (D187); gate 4b, its remedy, is **in the store** (F77, D188 to D191 built), counted, not timed: its stop rule was hit too (a phrase next to a trace id 4.7 times pieces off on `small`: the column opens of each call); with the columns kept from call to call (D195, D196, built) it is 1.12 times on `real-swe-smith` and 0.99 on `small`, warm (F77); the full measure on the seven data sets (F77): every answer the same, but a phrase next to a user id up to 14 times pieces off and next to an agent trace of about 1,000 spans up to 2.6 (a direction): D193's stop rule stays hit. Gates 5 and 6: DESIGN, reviewed |

**The short review of version 7 (2026-12-01): gates 3a-1 and 3a-2 may be built.** The blocker of version 6 is closed (only the trace number and the piece numbers are added outside `to_doc`). Three small points of that review are in this text now: a scan batch closes before the text that would pass 4 MB; the scan lock is first come, first served; the failed state of an append is set while the lock of the log is held. When the documents of a rebuild are compared with a control store, two documents of one span id are compared as a multiset.

**The old texts** are in git. Version 6: `git show 868f2b3:docs/DESIGN-PIECES.md`. Version 5: `git show d8bc33a:docs/DESIGN-PIECES.md`. Version 4: `git show 5220396:docs/DESIGN-PIECES.md`.

## The review of version 6, and what version 7 changed

Version 7 is a patch of version 6: the same document, with the changes of this table and no other. The review found the simplifications sound (a stitch in the span's own document covers every short phrase over a seam: 564 cases in its scratch test; only the last piece of a text can have fewer than eight positions; the physical copy keeps stored values, the eight columns and the terms; PLAIN is an end state). **Gate 3a-1 may be built. Gate 3a-2 was blocked by one finding (R1).**

| # | Finding or condition | What version 7 changed | The test |
|---|---|---|---|
| R1 | **A pending span that a rebuild writes again loses `trace_num`**: `apply` adds it apart from `to_doc` | 3.7, step 3: the rebuild adds the number the trace already has (`PendingTrace::num`). A list of everything that today's write path adds to a document outside `Fields::to_doc` (two things), and where a rebuild gets each. The equivalence test of gate 3a-2 compares every stored value, every column and every term | `pending_rebuild_keeps_trace_num`; check 5 of 12.1, by document |
| R2 | The memory of the scan was a measured batch: no bound for any text | 6.7, points 5 to 8: **one scan batch at a time for a store**; a batch is closed by the bytes of its texts, counted before one of them is indexed; a text over that size is a batch alone. No number of this rule comes from a measurement. The scan is outside the 64 MB count. One query that falls back in several segments at once: the lock is held for one batch only | `scan_batches_are_closed_by_text_bytes`, `parallel_segment_fallback_releases_query_leases` |
| R3 | The stop rule of gate 3b named a remedy before the cause | Gate 3b and risk 1: first measure where the bytes are; the remedy follows the largest part. A shared stitch cannot win back the bytes of a PLAIN hour. Gate 6 compares the bytes of the store with pieces off for a restart, a small cache and a trace over the cache | |
| R4 | The option that turns itself off before the limit was not in any commit | 3.5, step 1: the counter moves to the exhausted value, 2^56, and that is in the commit payload | `exhaustion_survives_a_reopen` |
| V1 | (condition) the mark must be on disk before the failure is known; where `open` looks | 3.8: the mark is written and flushed before the store reports the failure. A writer `open` looks after it has the writer lock and before anything touches the log; a read-only open only reads the mark | as in version 6 |
| V7, N6 | (condition) one owner asked for three times was read three times | 5.1: the requests of one text, and of one rebuild step, are grouped by owner document: one read for a group | `one_text_repeats_one_owner_beyond_cache` |
| N5 | (condition) | 3.7 and gate 3a-2: the overlap after rebuilds is counted, with a stop rule; its cost is not measured, and the text says so | `magpie-scale segments` |
| N7, old 7 | (condition) | 6.7, point 2: said in one sentence more | as in version 6 |
| Spool | (condition) a caller that already waits when an append fails | 3.8: `submit` looks at the failed state again under the lock of the log, before it appends | `inflight_submit_after_partial_append_is_refused` |
| Code | `Wal::open`'s rule is per file | 3.8, section 7: corrected. The test of that rule is in the list | `torn_record_does_not_hide_later_log_files` (`tests/model.rs`), `tear_log` |
| Code | A store folder has a writer lock of its own (`WriterLock`, commit `a3c7f83`, on its way to `main`) | 3.8, gate 3a-1: the check of the mark, the cleanup of the spool and every file change of a writer `open` come after `WriterLock::acquire`. The open item about the order of today's code is gone | `tests/second_writer.rs` (in the product) |
| also | Two small conditions of the review that are not in the list above | 3.6: the trial of a keep leaves no trace when it fails. 3.7: the copy of a committed document leaves out every field of pieces, also the stored ones | `failed_keep_has_no_side_effects`; check 5 of 12.1 |

**Gate 3a-1 changed in three small places** (its references, its spool and its read-back test are as in version 6): `open` looks for the mark and empties the spool after `WriterLock::acquire` (so 3a-1 needs commit `a3c7f83` first); one more test for a caller that waits (`inflight_submit_after_partial_append_is_refused`); one test of today is named in its list (`torn_record_does_not_hide_later_log_files`).


**Why version 6.** Three reviews each found new holes in the most complex parts. The review of version 5 closed N1 to N4 and item c, closed N5, N6, N7, old 7 and d with conditions, and found seven new things (V1 to V7). So this version is **simpler**, by two decisions of the main session (2026-12-01), and two that follow from them:

1. **A stitch at every seam, in the span that has the seam** (bench step 1e, F57). No span depends on the stitch of another span.
2. **The first hard case makes its trace and hour PLAIN.** One rebuild, no counter.
3. (follows) **A PLAIN text is written whole**, as a store with no pieces writes it. A PLAIN hour is today's format.
4. (follows) **A trace shares only while the writer has known it from its first span.** A trace that was not in the cache is PLAIN for its new writes. There is no table that knows a part of a trace.

**What is gone against version 5**: the set of stitched seams and its flag RELIED; the list "seams this span made the first stitch for" on the facts; the rule "a span that owns the second piece has the stitch"; the search of a stitch in another segment (and with it finding N2); the table state SINCE; the count of rebuilds; the rebuild with a new deduplication (a rebuild now writes whole texts: no table, no hash, no cut); the PLAIN hour with piece numbers.

**For the agent that builds gates 1 and 2: schema 11 has the same four fields, and what gates 1 and 2 build did not change.** One sentence of 2.1 has other words (why there is no `s_in` column).

A number here is **measured** (a file in `results/` or a FINDINGS section is next to it), **run** (a scratch test, section 17), an **estimate** (the method is next to it), or **OPEN**. Every claim about the code names the file and the function that was read.

## The findings of the third review, and what version 6 does

| # | Finding | What version 6 does | The test (section 12) |
|---|---|---|---|
| V1 | A bad checksum at a read-back was "recovered by a reopen": today's reopen drops the record with no word | `Wal::open` keeps today's rule (a record that is cut or damaged ends its file; `tear_log` in `tests/model.rs` is that contract). But a bad checksum that the RUNNING writer finds in a record it appended itself is not a crash tail: the commit fails, the store fails, and the writer leaves a durable mark (`wal/DAMAGED`). `open` refuses a store with the mark, before anything touches the log (a writer: after it has the writer lock). A read that fails with good bytes on disk is tried again; then the store fails with no mark and the next open replays (3.8) | `a_bad_checksum_at_read_back_marks_the_store`, `a_marked_store_opens_after_the_mark_is_removed`, `a_transient_read_failure_replays`; `tear_log` unchanged |
| V2 | A committed span that goes through `from_doc` and `to_doc` can change its cost by one nano-dollar | A rebuild is a **physical** rewrite: each stored value that is not a text goes into the new document as it is stored, and the eight fields that are not stored are copied from their columns. No `Span`, no float, no check of the span (3.7) | `rebuild_preserves_exact_cost_columns` |
| V3 | The guard of the 56 bits could take away the owner of a kept text | When the numbers run out, the writer makes no piece any more: the option acts as off, and that is decided for a span BEFORE anything of it is kept. The checks of 3.7 then run as for any replaced text (3.5) | `kept_owner_at_piece_number_exhaustion` |
| V4 | "The bytes of the dictionary" is not the size of the words list | A reservation grows with the list, in steps, before the list grows, with its containers (6.7). The scan: version 7, R2 | `compressed_dictionary_reservation_counts_live_capacity` |
| V5 | A scan can wait for ever when its map is larger than the budget | Version 7: a scan reserves nothing in the budget and waits for the scan lock only, which a batch in work always gives back; nothing waits for a release that cannot come (6.7) | `scan_workspace_larger_than_budget`, and a query that falls back after it filled cells |
| V6 | "A trace over `trace_cache_spans` is PLAIN" had no operation that made it true | Decision 4 above: a trace that is not in the cache when a write comes is PLAIN for that write. A trace too big for the cache is never in the cache. No mark on disk is needed: a PLAIN text has no piece, and an old hour with pointers is found by the look of 3.7 (3.7) | `crossing_trace_cache_limit`, `uncached_plain_trace_never_restarts_sharing` |
| V7 | "Owner documents read are at most the pointer runs" is false: one run can cross 256 owners | The work count is in pointer-piece occurrences and in owner documents after the runs are resolved; cache misses are counted apart (5.1) | `one_pointer_run_crosses_many_owners`; `a_trace_of_100000_spans_work_count` with the new counts |
| N5 | (condition) a rebuilt hour is written at the commit: it still disturbs the time order | Counted, with a stop rule against the same run with pieces off (gate 3a, gate 3b) | `magpie-scale segments` after rebuilds |
| N6 | (condition) | As V7 | |
| N7, old 7 | (condition) | As V4 and V5 | |
| d | (condition) | As V3 | |
| Spool | (condition) its folder, a failure before the answer, who may clean it | 3.8: a folder of its own; a failed append fails the write and the store; only the process that holds the writer lock empties it; it is never replayed and never uploaded | `second_writer_cannot_clear_spool`, `spool_full_disk_before_ack`, `spool_cleanup_after_kill`, `an_interrupted_spool_record` |
| Ends of time | (condition) an hour at the ends of `i64` | The delete of a rebuild has an open end where the hour line would pass `i64` (3.7) | `rebuild_extreme_timestamp_hours` |
| Soft claims | (condition) | A last piece can be under 256 bytes; the size of the tables is counted, not derived; the spool adds one coded batch in memory (3.10) | |

## What cannot work in the real store as the bench has it (kept from version 3)

| # | The bench said | What the code says | What this design does |
|---|---|---|---|
| 1 | "In a segment the piece numbers grow with the document number" (`bench/magpie/src/pieces/one.rs`, `Pass::find`) | A merge puts its segments one after the other in the order of TIME (`crates/core/src/merge.rs`, `CappedMerges::order`; Tantivy 0.27 `src/indexer/merger.rs`, `get_doc_id_from_concatenated_data`). `cluster_by_trace` sorts by trace id. A text that an `upsert` keeps puts old numbers into a new document | The reader checks each segment once; if not in order, it finds an owner among the spans of the trace (6.7) |
| 2 | Step 1f: one stitch, in the first span with the seam | An `upsert` can replace that span; three reviews found holes in the upkeep | **Not in step 3.** A stitch at every seam (step 1e). "One stitch for the first seam" is a later optimization with a design of its own (section 14, "later") |
| 3 | The reader state is made once for the whole index; `Ctx::pointed_owner` depends on other segments (`join.rs`) | A store gets a segment every 500 ms | The state of a segment comes from that segment alone. `pointed_owner` is not built (6.7) |
| 4 | A phrase alone is timed | The bench makes the whole answer of a segment first and holds one lock for a search | Risks 3 and 4 (section 14) |

## Summary

1. A text of 256 bytes or more is cut into pieces of about 1 KB. A new piece stays in its span. A piece that an earlier span of the same trace and hour holds is a pointer. No piece documents. (Kept.)
2. **Three invariants**: I1 pieces, I2 words, I3 seams (1.5). I3 is now a matter of one document: a span has the stitch of each of its own seams.
3. **Schema 11**: as in versions 4 and 5 (gate 1).
4. **The writer thread decides for each span when it takes it from the queue, and gives the document to the index at once**, with today's delete of an `upsert` in today's place (3.2).
5. **One flag can make a hard case: POINTED.** An `upsert` that loses an own piece which another span points to (or may point to: not known) marks its trace and hour dirty (3.7).
6. **A dirty hour is rebuilt at the ordinary commit, once, and is PLAIN after it**: one delete of the trace and hour, then every document of it again with its texts whole. A committed document is copied field by field as it is stored; a pending span is read back from the write log by a reference of 24 bytes (3.7, 3.8).
7. **A trace and hour is rebuilt at most once**: a PLAIN hour has no piece, so nothing in it can be lost (3.7).
8. **A trace shares only while the writer has known it from its first span** (3.4).
9. **A text that did not change keeps its part of the document** (3.6, gate 3c).
10. **Identity of a piece is a 128-bit hash and the length** (3.3).
11. **Reads**: one resolver of owners with a byte limit and counts (5.1).
12. **Search**: the exact scan search first; then the fast search. A short phrase over a seam is a plain phrase query on the span's own stitches. The reader budget counts what is really allocated (6.7).
13. **Build**: gates 1, 2, 3a (two changes), 3b (two changes), 3c, 4, 5, 6.

**The three biggest risks.** (1) The bytes: a stitch at every seam costs 0 to 2.4 points of raw against step 1f (**estimate**, 1.6); `small` is then 0.4 to 0.8 points under today, before the other differences of the store. (2) Sharing is lost on every hour that gets a hard case, and for every trace after a restart: how much is not measured. (3) With `Durability::None` every write goes to a spool file.

---

## 0. Words used

- **Piece**, **own piece**, **pointer**, **owner**, **recipe**, **run**: as before. A recipe is the numbers of all pieces of one text, in order.
- **Glued pair**: two pieces whose numbers follow each other (n, n+1) and that are next to each other in the own text of one span.
- **Seam**: two pieces that follow each other in a recipe and are not a glued pair.
- **Stitch**: the words of the 8 positions before a seam and the 8 after it, with positions, not stored, in the span that has the seam.
- **Table**: the writer's memory of one trace and hour: hash of a piece to its number.
- **Hour** of a span: `started_at.div_euclid(3,600,000)`.
- **W**: the words fields `w_in`, `w_out`.
- **Pending span**: a span that the writer took since the last commit. Its document is in Tantivy's buffer and cannot be read back.
- **Reference**: where the JSON of one pending span is in the write log or in the spool: 24 bytes.
- **Hard case**: a write after which I1 cannot be proved from memory.
- **Dirty**: a trace and hour that has a hard case in this commit.
- **Rebuild**: at the commit, a dirty hour is deleted and every document of it is written again, whole.
- **PLAIN**: a trace and hour whose texts are written whole: no piece, no pointer, today's format.

## 1. The shape

### 1.1 In plain words

- A text under 256 bytes stays whole, as today.
- A longer text is cut (1.3). For each piece the writer asks the table of the trace and hour.
  - Not known: the piece is **own**. Its text goes into `input` or `output` of this span.
  - Known: a **pointer**. The span keeps the number (in the recipe, and as a term `r_piece`). The words of its pointer pieces that its own text of that field does not have go into W.
- **The copy rule** (F59, D89): a run of repeated pieces under 512 bytes, in a text that has other pieces too, stays own text.
- The own pieces of one text have numbers that follow each other. Own pieces that are next to each other in the text have positions that follow each other. Between two runs of own pieces is a gap (an empty value).
- At each of its seams the span keeps a stitch, in its own document.
- The bytes at the end of a text that hold no word (at most 256) are kept apart (`r_in_end`, `r_out_end`).

### 1.2 Example: three spans of one trace, one hour

A to G are pieces of about 1 KB. Numbers in brackets.

| Write | Text | What the document gets |
|---|---|---|
| S1, the root, `upsert` at its start | input = A B C | `input`: 3 values. `p_in`: run 1..3. `o_in`: 3 values. No `r_in`. No stitch: (1,2) and (2,3) are glued |
| S2, a model call | input = A B C D, output = E | `input`: D [4]. `p_in`: 4. `r_in`: 1..4. `r_piece`: 1, 2, 3. `w_in`: the words of A, B, C that D does not have. One seam, (3,4): a stitch in `x_in`. (1,2) and (2,3) are glued in S1: no stitch. `output`: E [5] |
| S3, a model call | input = A B C D E F | `input`: F [6]. `r_in`: 1..6. `r_piece`: 1..5. Three seams, three stitches here: (3,4), though S2 has one for it too; (4,5): 4 is of S2's input, 5 of its output: not glued; (5,6) |
| S1 again, `upsert` at its end | input = A B C, output = G | The input did not change: it keeps 1, 2, 3 (3.6, from gate 3c). The output is new: G [7]. The old document goes. S2 and S3 are not touched, and nothing is rebuilt |

A phrase of 5 words over the end of C and the start of D is found in the stitch of S2 and in the stitch of S3, each in its own document. A phrase inside A is found in S1's own text; S2 and S3 are found by the list `r_piece = 1`.

### 1.3 The cut (code: `crates/core/src/cut.rs`, `Cutter`; in the store since step 2)

1. **End bytes.** The bytes after the last word, at most 256, are taken off (`words_end`).
2. **A known end piece first.** NOT in the store, and not in step 3 (decision of 2026-12-01). In the bench only.
3. **Cut by content.** A gear hash; from 256 bytes on, a cut where the top 10 bits are zero; forced at 8,192 bytes.
4. **Move the cut forward to a safe border** where the piece has 8 positions or more.

- **C1** and **C2**: measured on 2,169,737 spans (`results/pieces-1d-TABLES.md` section 7), tested in `cut.rs`.
- **The cut depends on the text alone.** The rule "an unchanged text keeps its part" (3.6) needs that.
- **What rule 2 is worth, measured** in the first bench step (`results/pieces-real-TABLES.md`, section 7): 0.73 points of raw on `heavy`, 0.40 on `real-lmcache`, 0.47 on the full history, 0.05 on `real-swe-smith`. The numbers of F59 are WITH rule 2: a store without it is larger by about that much (**estimate**: another index shape). To measure in gate 3b.

### 1.4 The scope: one trace and one hour (kept)

- A span points only to a piece of its own trace, owned by a span that starts in the same hour.
- The hour: `drop_before` removes every span before a whole hour (`Writer::finish_drop` in `store.rs`: one delete of `started_at < cutoff`). The trace: a delete for privacy removes whole traces (D46).

### 1.5 The three invariants

After every commit, for every live span E:

- **I1, pieces.** Each number in a recipe of E has exactly one live document that owns it, of E's trace and hour.
- **I2, words.** For each text field of E: W holds exactly the words of E's pointer pieces of that field that E's own text of that field does not have.
- **I3, seams.** For each two pieces (x, y) that follow each other in a recipe of E: they are a glued pair in a live document, or E's own document has the stitch of that seam.

A number names the same bytes for ever: it is never used again (D81), and a text keeps a number only when the text is equal (3.6). So a piece in a dead document still says the truth. The search may use it. It must never need it.

### 1.6 The bytes: measured in the bench, and an estimate for a stitch at every seam

Store / raw, zstd 9, 1 MB blocks. Throw-away indexes, not a store.

| Data set | Today | Step 1e: a stitch at every seam, no copy rule (**measured**, F57) | Step 1f: the first seam only, with the copy rule (**measured**, F59) | **Step 3: a stitch at every seam, with the copy rule (estimate)** | Its stitches, % of raw (estimate) | Against 1f, points | Under today, points |
|---|---|---|---|---|---|---|---|
| `heavy` | 0.423 | 0.253 | 0.246 | 0.252 to 0.257 | 1.01 to 1.45 | 0.6 to 1.1 | 16.6 to 17.1 |
| `small` | 0.440 | 0.445 | 0.420 | 0.432 to 0.436 | 2.68 to 3.05 | 1.2 to 1.6 | **0.4 to 0.8** |
| `real-swe-smith` | 0.330 | 0.295 | 0.292 | 0.292 to 0.293 | 0.44 to 0.52 | 0.0 to 0.1 | 3.7 to 3.8 |
| `real-wildchat` | 0.591 | 0.581 | 0.578 | 0.578 | 0.16 to 0.19 | 0.0 | 1.3 |
| `real-lmcache-new` | 0.372 | 0.345 | 0.343 | 0.343 to 0.344 | 0.40 to 0.45 | 0.0 to 0.1 | 2.8 to 2.9 |
| `real-lmcache` | 0.268 | 0.051 | 0.041 | 0.050 to 0.058 | 1.02 to 1.78 | 0.9 to 1.7 | 21.0 to 21.8 |
| full history | 0.247 | 0.066 | 0.051 | 0.066 to 0.075 | 1.59 to 2.56 | 1.5 to 2.4 | 17.2 to 18.1 |

- **The method of the estimate.** The copy rule (a run of repeats under 512 bytes stays own) is kept; it removes seams. So: the seams of the run of step 1f (`counts.seams` in `results/pieces-1f-<data>.json`: 734,730 on `heavy`, 535,725 on `small`, 881,082 on `real-lmcache`, 6,267,620 on the full history) times the bytes of one stitch. The low end takes the bytes of a stitch of step 1e (the bytes of `x_in` and `x_out` in `results/pieces-1e-<data>.json` over its stitches: every seam, most of them repeats of a seam of an earlier span). The high end takes the bytes of a stitch of step 1f (first seams only: each has new words). The store value is the value of step 1f, minus its stitches, plus the estimate. **It is an estimate: the real number is a measure of gate 3b.**
- **`small` is the thin one**: 0.4 to 0.8 points under today, before the other differences.
- **The store will differ from this estimate** in known ways: no rule 2 (larger: 0.05 to 0.73 points, 1.3); the stored previews (larger, 5.3); no recipe for a text with no pointer (smaller, 2.2); the gap of 64 (smaller: 0.56 points on `real-swe-smith`, measured, 2.3); hours that end PLAIN and traces that do not share (larger: today's bytes for them).
- W is the largest cost of a pointer: 5.10% of raw on `small`, 6.57% on `heavy`, 1.27 to 2.05% on the others (**measured**, `results/pieces-1f-TABLES.md`).

## 2. The schema of step 3: schema 11

### 2.1 The fields of pieces (on span documents)

| Field | Since | Tantivy options | Value |
|---|---|---|---|
| `p_in`, `p_out` | 10 | `u64`, `FAST` | The numbers of the span's own pieces of this text, as runs (`first << 8 \| count - 1`). The numbers follow each other, so the values are one long run cut at 256 pieces |
| `o_in`, `o_out` | 10 | `u64`, `FAST` | For each own piece: `end position << 1 \| gap` |
| `r_in`, `r_out` | 10 | `u64`, `FAST` | The recipe, as runs. **Only when the text has a pointer** (2.2) |
| `r_in_end`, `r_out_end` | 10 | text, `STORED` | The end bytes |
| `r_piece` | 10 | `u64`, `set_indexed()` | One term for each pointer piece, once. Also for a piece that the span owns and has a second time in a text |
| `w_in`, `w_out` | 10 | text, `Basic`, tokenizer `whitespace`, not stored | W: I2 |
| `x_in`, `x_out` | **11** | text, `WithFreqsAndPositions`, no fieldnorms, not stored; every value is given as tokens (`add_pre_tokenized_text`) | The stitches of the text, as one value. The stitch of the seam before piece i of a text of n pieces has slot `n - 1 - i`: the positions `slot * 32 .. slot * 32 + 31`, the first word after the seam at `slot * 32 + 16` (as the bench, `stay.rs`, `Kept::new`) |
| `pv_in`, `pv_out` | **11** | text, `STORED` | The first 200 characters of the text, when a pointer starts inside them (5.3) |

- Value j (not empty) of `input` is own piece j: number `first + j`, value j of `o_in`. An empty value of `input` is a gap.
- A pointer is in `r_in` and in `r_piece` only.
- Version 3 had two more columns (`s_in`, `s_out`: which seams have a stitch) for the writer after a restart. They are not needed: every seam of a span has its stitch in that span, so no code asks which seams have one. The reader gets the two pieces of a stitch from the slot and the recipe, as the bench does.
- The size of a stitch is 8 positions (D89). With 8, a phrase of 9 positions or fewer over a seam is whole inside the stitch.
- That a value given as tokens keeps its positions: tested in the bench (`stay.rs`, `the_slots_of_stitches`), and the review read it in Tantivy's source. To test on a store in gate 1.
- `meta.json` and each S3 manifest grow by 4 fields: **estimate** 1 KB (2.6 KB for the 11 fields of schema 10).

### 2.2 A text with no pointer has no recipe

`r_in` is written only when the text has a pointer. A reader takes the own numbers as the recipe when `r_in` is empty. In step 2 the three columns cost 0.69 points on `small`, where 70% of the cut texts are one piece (F58). **Estimate**: about a third of that is saved (`r_in` and `p_in` have the same values there). "The text has a pointer" is then one look at the column.

### 2.3 The gap: 64 positions, a guard, and the size limit of today (decision of 2026-12-01)

Today an empty value is 4,096 positions (`tokenizer::GAP`, D80), and a phrase of 4,096 positions or more is refused (D82; `query.rs`, `MAX_PHRASE_POSITIONS`, which is `GAP`). The gap costs 0.56 points of raw on `real-swe-smith` and 0.04 on `heavy` (**measured**, `results/pieces-1f-TABLES.md` section 6: 64 against 4,096).

- **The gap becomes 64 positions.** No store has a gap today (`Fields::to_doc` never adds an empty value).
- **The guard.** A phrase can match over a gap only when the query leaves out 64 positions or more between two of its words that follow each other. A position is left out where a word too long to index stands (`tokenize` keeps the positions). So: take the DISTINCT positions of the words of a part, in order; when two neighbours are more than 64 apart (64 positions or more left out between them), the query is refused (`InvalidQuery`). 63 left out: answered.
- **Run** (section 17): on an index with the store's schema and analyzer, a phrase and a regex phrase with fewer than G positions left out never matched over a gap of G; the first match is at exactly G; with a word too long to index on both sides of the gap, at G + 2. For G = 4,096 and for G = 64.
- **The size limit is a number of its own**: `MAX_PHRASE_POSITIONS` stays 4,096 and no longer follows the gap. It bounds the work of one query (the review: the bench's list of different words is quadratic, `one.rs`, `Phrase::weight`; the store uses a map).
- **What it costs today's API:** the size limit: nothing, it is D82 as it is. The guard: a part with 64 or more words too long to index in a row (each 256 bytes or more: 16 KB of such words with no shorter word between) is refused; today it is answered when the part is under 4,096 positions. It goes into the three READMEs, D80 and D82, and `testdata/query-examples.json` gets a case.

### 2.4 Old stores, and what does not change

- A store of schema 10 is refused at `open` (`check_schema` in `store.rs`). The way up: `export` with the old build, `magpie-server import` with the new one (D45, D53).
- `error`, `attributes`, `events`: not cut. No new document type: the span index holds spans only.
- The commit payload (`CommitInfo`: `next_piece`) does not change.

## 3. The write path

### 3.1 `Store::add`: no change

`Store::add` (`store.rs`): `normalize`, `settle_cost`, the mask (`Mask::span`), the log record (`self.record`), then `prepare_spans`. The cut and the hash see masked text only (D77). **Run** (version 5): the record in the log file holds the masked text and the settled cost.

### 3.2 The threads. Documents go to the index in the order of the queue

| Where | Today (step 2 with the test switch) | Step 3, for a store that has or makes pieces |
|---|---|---|
| Caller's thread, `Store::add`, `prepare_spans`, `Fields::to_doc` | the log record; validate, `SpanFact::of`, the cut, the values | The log record, with the byte range of each span in it (3.8). Validate, `SpanFact::of`, the cut (one tokenizer pass), a hash of each piece and of each text. `to_doc` leaves a cut text out of the document |
| Writer thread, `Writer::apply`, for each span in the order of the queue | the trace number, the piece numbers, the delete of an `upsert`, `add_document` | The same, and before `add_document`: the check of the old version (3.7), the table look-up of each piece, the values, W, the stitches (3.5). **The document goes to the index at once**, after the delete of an `upsert`, as today |
| Writer thread, `Writer::commit_inner`, at its start | | The rebuild of each dirty trace and hour (3.7) |
| Tantivy's indexing thread | tokenizes all text, between two commits | tokenizes own text and W, between two commits |

- **The order of decisions** is the order of the queue, which is the order of the log (`Store::submit` appends the record and sends the message under the log's lock).
- **Today's delete of an `upsert` stays as it is and where it is**: the two terms `trace_id` and `span_id`, with no hour, right before the `add_document` of that span. So `upsert(s, hour 1)` then `write(s, hour 0)` leaves two documents, and the other order one (**run**, version 5).
- **The time order of an import stays** (D53), and D55 (no delete for a span of a new trace). The memory model stays (3.10).
- A write to a trace and hour that is already dirty is not given to the index: the rebuild adds it. Its facts, its delete (for an `upsert`) and its reference are made as for any write.
- A text with no pointer costs no tokenizer pass on the writer thread.
- A store with no piece and the option off (`next_piece` is 0) runs today's `apply`, with no reference and no spool.

### 3.3 The identity of a piece

**A piece is known by a hash of 128 bits and its length. This is identity by chance, not by proof.**

- The hash: two SipHash values of the standard library (`RandomState`), with keys made at `open`, kept in memory only. The input: the hour, the length, the bytes. The caller's thread makes it.
- **A table hit compares the bytes when the owner's bytes are in memory**: the owner is a span of the same batch (`apply` keeps the texts of a batch until it has done the whole batch; the queue counts them until then), or the same span. A hit with other bytes is not a hit: the piece is own, gets a fresh number, and is not put in the table. It is counted.
- **Else the hash is trusted.**
- **The chance** that two unequal pieces of one length have one hash: 2^-128, if the two values act as random numbers (an **assumption**: SipHash is a keyed function, and the keys never leave the process). For a table at its limit of 65,536 pieces: at most 2^-97 (n² / 2^129). For 10^12 such tables: under 10^-17 (**estimate**).
- **The hash of a text** (over its piece hashes and its end bytes) is used in 3.6. Two texts with one such hash are **equal by the hash**, with the same chance. They are not proved equal.
- **The test hook stays**: `testing::PIECE_HASH` gives two unequal pieces one hash. In one batch they must stay two pieces. Over two batches the second span points to the first piece: the test writes this down. The same for the hash of a text.

### 3.4 The table, and which traces share

**A trace shares only while the writer has known it from its first span**: it was new when its first write came (`PendingTrace::new`: no summary in the index, so no span there; or a `delete_trace` in this commit emptied it), and its facts never left the cache since. Its hours then have tables that know EVERY live piece.

**Every other trace is PLAIN for its new writes**: a trace that was not in the cache when a write came (after a restart, after `FactCache::shrink` let it go, a trace with more spans than `trace_cache_spans`, which is never in the cache), and a store with the option off. A PLAIN text is written whole.

- This is decided in `apply`, at the first write to the trace in a commit, before any text of that write is planned: the trace is new, or its cached facts say "shares", or it is PLAIN. The mark "shares" is a part of the cached `Facts`; a trace whose facts were read back from the index (`committed_facts`) does not have it.
- **Nothing on disk says PLAIN, and nothing needs to.** A PLAIN text has no piece: a later `upsert` finds no piece value in its columns (3.7, row 2). An old hour of such a trace that still has pointers (made while the trace shared) stays correct as it is; if a write ever loses one of its pointed pieces, the look of row 2 finds the pointer and the hour is rebuilt.
- **What it costs**: a trace that goes on after a restart or after it left the cache stores its later texts as today. **To count** in gates 3b and 6 ("texts written whole because the trace was not in the cache", in bytes).

In `Facts` (`store.rs`), for a trace that shares: one table for each hour that has a cut text. `apply` moves the tables from the cached `Facts` into the `PendingTrace` at the first write to the trace in a commit; `commit_inner` puts them back with the facts (`self.cache.put`).

| Part | What it holds | Bytes |
|---|---|---|
| An entry | hash (16), number (8), length (4), flags (1): POINTED, GLUED | 32 |
| The index of the entries by hash | places (as `Big::places`) | about 6 |
| On `SpanFact` | one pointer more. Behind it, for each cut text: its hash (16), its first own number (8), its count of own pieces (4) | 8 for each span; about 28 for each cut text |
| On a pending span | its reference (3.8) | 24 |

All byte numbers: **estimates** from the structs. To measure with a test like `cache_memory`.

- POINTED: a pointer was made from this entry. It is never cleared, and **it only ever says "dirty"**. GLUED: this piece and the next number are a glued pair.
- **The state of an hour of a trace that shares**: it has a table, or it is PLAIN (after its rebuild). A dirty hour has no table until its rebuild.
- **The piece part of a span fact is known or not known.** Known: `apply` set it (also "this span has no piece"). Not known: the fact was read back from the index.
- **What is in a table is exact.** An entry is made when its piece is made. A flag is set when its fact happens. No entry is read back from the index.
- **The limit is hard: 65,536 entries for a trace.** At the limit the table stops learning: a later new piece is own and is not put in. The table keeps the piece number at which it stopped (the stop place). An own number at or above it has no entry and no pointer: that is known. Nothing is removed for room, in a commit or in one batch. An old entry can still give a pointer after the stop, and then gets POINTED; the table does not start to learn again.
- An entry goes only with: its text, when 3.7 proves that nothing points to it; its hour, when the hour gets dirty; its trace.

| Event | Code read | What happens to the tables |
|---|---|---|
| A commit | `commit_inner`: `self.cache.take`, `self.cache.put` | They go back with the facts |
| `delete_trace` | `apply`: `delete_term(trace_id)` on both indexes, then a new `PendingTrace { reset: true }` | The pending tables go with the old `PendingTrace`; the cached ones are not taken after a reset. The trace is new again: it shares |
| `delete_traces` | `delete.rs`: the commit before it, then `self.cache.forget_nums` | Go with the facts |
| `drop_before` | `drop_old`: the commit before it; `drop_inner`: `self.cache.forget_before(cutoff)` | Go with the facts of every trace that starts before the cutoff. Such a trace is PLAIN for its later writes |
| A commit fails | `Writer::forget`; the store refuses every write (`Shared::failed`) | The whole cache goes |
| A trace leaves the cache | `FactCache::shrink` | Its tables go with it. It is PLAIN from then on |
| `open`, `repair`, replay | | No table. Every trace that the index holds is PLAIN for its new writes |

### 3.5 One span on the writer thread

In `apply`:

1. **Do the numbers run out?** A run holds its first number in 56 bits (`cut::runs`: `first << 8`). When `next_piece` plus the pieces of this span would pass 2^56, the writer makes no piece from now on: **the option acts as off** for this span and for every later one (also after a reopen: `next_piece` is in the commit). This is decided first, before anything of the span is kept or planned. No number wraps. **The off state is in the commit**: at that moment `next_piece` is set to 2^56, the exhausted value, and `payload` writes it as any value of the counter. A store whose `next_piece` is 2^56 or more makes no piece, at every open. (Else: a span that needs two numbers when one is left turns the option off and takes none; after a reopen a span that needs one number would be cut again.)
2. **An `upsert`: the old versions** (3.7). The pending version first (`PendingTrace::facts`), then the committed one; a pending fact whose piece part is not known (it was written to a dirty hour) is not looked up in the index: its hour is dirty already. A text that did not change keeps its part (3.6, from gate 3c; never when the option is or acts as off). A hard case: the hour of the old version gets dirty. Else the entries of each old text that is changed or gone are taken out of the table BEFORE the new text is planned: a new text must never point to a piece of the version it replaces.
3. If the hour of the new span is dirty: stop here (3.2).
4. **A PLAIN trace or hour, or the option off**: each text is one value, as today. No piece column. Go to 9.
5. For each cut text that is new or changed, for each piece by its hash: no entry: **new**. An entry: a **pointer**; the entry gets POINTED.
6. The copy rule (F59): a run of pointers under 512 bytes, in a text that has other pieces, becomes own. A second time of one piece in one text is a pointer to the span itself.
7. Numbers: the own pieces of the text (new pieces and copies) get numbers that follow each other, from `Writer::next_piece`. New pieces go into the table; copies do not.
8. **For every cut text**: two pieces that follow each other in the text are glued when both are own here and next to each other (their numbers then follow each other): the first gets GLUED. A pair of two pointers is glued when the table says GLUED for the first and the second is the next number. Every other pair is a seam, and **each seam gets its stitch in this document**. For a text with a pointer: one tokenizer pass for W (I2), the words of the stitches, and the stored preview (5.3).
9. The delete of an `upsert` as today, then `add_document`. The facts of the span get their piece part.

### 3.6 A text that did not change keeps its part of the document (gate 3c)

Without this rule the common pattern is a hard case: a parent span is written at its start, its children point to its input, the parent is written again at its end with the same input. Its hour would be rebuilt and be PLAIN.

The rule. A text of the new version **keeps its part** when all of this holds:
1. the old version is **one** document (pending or committed), in the **same hour**, of a trace that shares, and its facts are in memory with their piece part known;
2. the hash of the text is the hash of that text of the old version (the two texts are equal by the hash, 3.3; the cut is then the same);
3. the table has every piece of it, and steps 5 to 8 of 3.5, run with "a piece whose entry has a number of the old own run is own", give the old own run again: the same count, and for each own piece with an entry, the same number at the same place.

Then the new document gets, for that text, the same own numbers and the same recipe, and its values, its end bytes, its W and its stitches are made again from the text that came and written whole into the new document. Every other text of the span is new or changed: fresh numbers.

**The check of point 3 is a trial.** Steps 5 to 8 of 3.5 set POINTED and GLUED, put entries into the table and take numbers. A trial does none of this for real: it works on a list of its own and is put into the table only when the text is kept AND no text of the same span made its hour dirty. A keep that fails, or a span whose other text is a hard case, leaves the table, the flags and `next_piece` as they were. Test: `failed_keep_has_no_side_effects` (a copy in the text; one kept text and one hard text in one span).

**Why this keeps I1 to I3.** For that text the piece fields of the new document are the piece fields of the old one. The old document goes and the new one comes in one commit. So every pointer to its pieces has its one live owner (I1), W is made from the same text and the same pointers (I2), every glued pair is there as before and the span has the stitches of its own seams (I3). No other document is read or written, and nothing of another span changes.

**When it does not apply** (the text is then changed, and 3.7 decides):

| Case | Why |
|---|---|
| The trace does not share (after a restart, after it left the cache, too big, the option off, the numbers ran out) | Its texts are whole; nothing to keep, and nothing can be lost |
| The table stopped learning before the text was written | No entries for its pieces. Nothing points to them either: fresh numbers |
| Two or more live copies of the span id | Not one old document |
| The span moves to another hour | The pieces are of the old hour |
| The hour is dirty or PLAIN | No table |
| A later build with other cut rules | The pieces differ: the check of point 3 fails |

**Why it is not "the same numbers for kept pieces".** A text keeps all of its part or none of it. A piece never keeps a number on its own. So the own numbers of every text follow each other, always, and a pair of old numbers never stands in a new order (finding 5 of the first review).

**Why the hash of the text, and not only the entries**: a copy (3.5, step 6) has no entry of its own. Two texts that differ only in a copy would pass the check of the entries, and a number would name two different byte strings.

### 3.7 The hard cases, the dirty mark, and the rebuild

**A hard case is a write after which I1 cannot be proved from what is in memory.** I2 and I3 are matters of one document now: no write to one span can break them for another. Not known always means dirty.

| # | The write | What must be proved, else the hour of the old version is dirty |
|---|---|---|
| 1 | An `upsert`; an old version has its piece part known, and a text of it is lost (changed, gone, in another hour; before gate 3c: every text) | For each own number of that text: an entry that is not POINTED, or the number is at or above the stop place of the table |
| 2 | An `upsert`; the piece part of an old version is not known (the trace does not share) | **Read only what is needed**, from the last commit. The columns of the old document: no value in `p_in`, `p_out`: nothing to prove (a text that is whole, or a span that only points). Own pieces: a look in the word list of `r_piece` of each segment for a term inside its own run (**run**, version 5: the terms are in the order of the numbers). None: nothing points to it. One (also of a dead document: a false alarm is safe): dirty |
| 3 | A new span (`write`, or an `upsert` of an id that is not there) | Always proved: a new document changes no other |

- A span id with two or more live copies has one fact for each copy. An `upsert` checks each copy. No text is kept (3.6).
- In row 2 no pending span can point to a piece of the old version: a pointer is only made from a table entry, and a trace that does not share has no table. So the last commit is the whole truth there. Its cost: the two terms of the old document in each segment, its columns, and one range look for each own run in each segment.
- `delete_trace`, `delete_traces` and `drop_before` are not hard cases: owner and pointers go together (1.4). No call deletes one span.

**The dirty mark.** `PendingTrace` gets the set of its dirty hours. Several hard cases of one hour in one commit are one mark and one rebuild. At the mark the table of that hour is dropped. From then on a write to that hour is not planned and not given to the index. No pointer goes over an hour line, so a rebuild cannot make another hour dirty.

**The rebuild of a dirty hour**, in `commit_inner`, before the summaries and before the first of the two commits. **It writes every text whole, and the hour is PLAIN after it.**

1. **The final documents of the hour**, from the whole trace:
   - **committed**: every live document of the trace in the last commit (`Writer::view`: one searcher, held for the whole rebuild) that starts in the hour: the term `trace_id`, each document by its address, the time and the span id from the columns. By document, not by span id. Without the span ids in `PendingTrace::replaced`. None at all after a `delete_trace` (`reset`);
   - **pending**: every fact in `PendingTrace::facts` that starts in the hour, with its reference. These are exactly the spans of this commit that are left (`Facts::take` already took the replaced ones).
2. **One delete**: "the term `trace_id` and `started_at` in the hour". The hour is the half-open range from `hour * 3,600,000` to the next hour line (the floor rule, negative times too). Where a line would pass the ends of `i64`, that end of the range is open (`time_range` takes an end that is not set, as `finish_drop` uses it). `started_at` is indexed (`span.rs`, `schema`): no new field. **Run** (version 4; and the review, with 1 and 4 indexing threads, sorted and not, two hours, a second rebuild): this delete kills the committed documents of the hour and the ones this commit already gave to the index, and nothing else.
3. **The adds**, after the delete:
   - **a committed document, as a physical copy.** Each stored value goes into the new document as it is stored, but for the fields of pieces: `input`, `output` and **every other field of pieces, also the stored ones** (`r_in_end`, `r_out_end`, `pv_in`, `pv_out`): the whole text that is added below already has the end bytes, and a copy of them would put them there two times. A text that is empty gets no value. Of the copied values: an integer as an integer (the three costs are stored as `u64` nano-dollars: `cost_nanos`, `input_cost_nanos`, `output_cost_nanos`), the attributes as the stored object, in the stored order (the parent id stays before the texts: `ParentOf`). The eight fields of a span that are not stored (`doc_type`, `trace_num`, `is_root`, `has_error`, `has_input`, `has_output`, `duration_ms`, `total_tokens`; `span.rs`, `before_pieces`) are copied from their columns. The two texts are read whole through the resolver (5.1), which reads the last commit and its live owners, also an owner that is not a final document (it is in `replaced`); each text is added as one value. **Not through `from_doc`, `Span` and `to_doc`**: that path divides a cost by 1e9 and multiplies it again (the review showed 4300341406454789 become 4300341406454790), and it checks a span (`validate`) that was accepted long ago;
   - **a pending span**: read back by its reference (3.8), then `to_doc` with no cutter, **and then the trace number is added, as `apply` adds it**: `doc.add_u64(trace_num, PendingTrace::num)`. The number is the one the trace already has in this commit (`Writer::number` gave it when the span was first applied); no new number is taken. The record holds the span after `normalize`, `settle_cost` and the mask: none of the three runs again.
   - The order: the committed documents in the order of the index, then the pending spans in the order of the queue.
   - **Everything that today's write path adds to a document outside `Fields::to_doc`** (read: `prepare_spans` calls `to_doc` and nothing else; `Writer::apply`; the path of a big trace, `Big`, keeps facts only; `cluster_by_trace` is a setting of the index, `create_index`: `sort_by_field`, not a value of a document):

     | Value | Where today | In a rebuild |
     |---|---|---|
     | `trace_num` | `apply`: `doc.add_u64(self.fields.trace_num, p.num)` | A pending span: `PendingTrace::num`. A committed document: its column |
     | The piece numbers: `p_in`, `p_out`, `r_in`, `r_out` | `apply`: `Fields::number_pieces` | None: a rebuilt text is whole and has no piece |

     Nothing else. So a rebuilt document must be, field for field, the document that today's path writes for the same span with no cut. **The test of gate 3a-2 holds exactly that** (check 5 of 12.1): a control store gets the same writes with no rebuild and no cut; for every span the two documents have the same stored values in the same order, the same value in every column, and the same terms with the same counts and positions in every indexed field. For pending spans and for committed ones. `pending_rebuild_keeps_trace_num` is the short form of it: an hour with pending spans only, and one with both kinds, in two traces; then a trace query with a text condition on a span (`find_traces` joins by `trace_num`), a drop, a reopen and a purge.
4. **The facts are not touched.** A rebuild is not a logical write: it never calls `apply`, `Facts::take`, `Running` or `rollup::Taken` for a span that stays. Only the piece part of the facts of the hour changes ("no piece"). The saved sums, the summary and the session rows are made from the facts as in any commit, and `Writer::text_bytes` and `Writer::spans` (D42) do not count a document that is only written again.
5. The hour is PLAIN for as long as the facts of its trace are in the cache; after that the trace is PLAIN as a whole (3.4).

- **Why the plan covers the whole trace**: `PendingTrace::facts` and `PendingTrace::replaced` are of the trace, not of an hour.
- **The order of the operations.** Every delete of this commit for the trace has a lower operation number than the adds of the rebuild, and Tantivy applies a delete to documents with a lower number only (`index_writer.rs`, `delete_query`; the numbers are given before the indexing threads run). `new_index_writer` keeps using up one number first (`store.rs`).
- **A trace and hour is rebuilt at most once.** After its rebuild no document of the hour has a piece, and no later write to it makes one (PLAIN while cached; PLAIN as a trace after). So row 1 and row 2 find nothing to prove there, for ever. (A `delete_trace` and a new trace under the same id is a new life.)
- **What is lost**: sharing on every hour that is changed after another span pointed into it, and it does not come back. **Gate 3b counts it** (trace hours made plain, and their bytes).
- **Where the rebuilt documents land**: in the newest segment, at the commit, as the new version of an old span does today. **To count**, with a stop rule (gate 3a-2), against the same run with plain upserts of old spans. What the overlap costs (lists that stop early, retention by whole files) is **not measured**.
- **An error in a rebuild** fails the commit before the traces commit; the store then refuses every write (`Shared::failed`, D68). What the next `open` does: 3.8.
- Counts: `testing::WORK` gets "hard cases" (one number for each row), "trace hours rebuilt", "documents written by a rebuild", "documents given to the index and then deleted by a rebuild", "spans read back from the log", "texts kept", "texts written whole because the trace does not share".

### 3.8 The pending spans, read back from the write log or from a spool

A rebuild needs every pending span of its hour again, whole. Its document is in Tantivy's buffer. Its text is in the write log.

- **A record today** (`wal.rs`): `len u32 | crc32 u32 | seq u64 | JSON`, and the JSON is one `Op::Spans { replace, spans }` for a whole call. A batch whose JSON does not fit `u32` is refused before it is appended (fixed in the product now, apart from this design).
- **The reference of a span: 24 bytes.** The file (the number of its first record, 8), the byte place of the span's JSON in the file (8), its length (4, by the same checked helper), a checksum of these bytes (4).
  - `Wal::encode` writes the same bytes as today, span by span, and notes where each span starts and ends, with its checksum.
  - `Wal::append` gives back the file and the place of the record. `Store::submit` sends them with the message.
- **The records of a commit are there at its commit, and they do not move.** `append` writes each record to the file at once. A file goes only in `Wal::committed`, when a commit holds all its records; a later batch that is still in the queue keeps its file alive. `commit_inner` calls `committed` after both commits. **Run** (version 5, and the review: append, a new file at a commit, a reopen, a `repair` commit at the old number, the commit of the replay: every reference stayed readable until its commit).
- **Reading back**: with a file handle of its own and a read at a given place; never a seek on the handle that appends. The bytes at the reference, the checksum, `serde_json::from_slice::<Span>`. One span is in memory at a time.
- **A replay** (`Store::open`): `Wal::open` reads each record whole, as today, and also gives the byte range of each span in it. The files of replayed records stay until their commit (`sealed`). `repair` commits the traces index alone, at the old number: it deletes no log file that a later record is in.
- **`Wal::open` keeps today's rule, which is per file**: a record that is cut or has a bad checksum ends ITS FILE: the rest of that file is dropped. Later files are still read, and their records are taken when they go on exactly at the next record number (after such a crash the store wrote on in a new file); a gap in the numbers stops all replay (`wal.rs`, `Wal::open`; `crates/core/docs/agent-storage.md`). After a power loss with `Durability::Os` the tail of a log file can hold a damaged page before a whole record; neither was promised. Two tests of the model hold this and must pass unchanged: `tear_log` (a cut at any byte, or one flipped bit in the last record: the store opens as a prefix of the accepted writes) and `torn_record_does_not_hide_later_log_files` (a torn record, then an answered write in the next file, then a second crash: that write is still there).

**A bad checksum at a read-back is not a crash tail.** The process that reads appended that record itself and answered the caller.

1. The read is tried a second time, with a new file handle.
2. **The read call fails both times** (the bytes may be good): the commit fails and the store fails (D68), **with no mark**. The next `open` replays the log as today. If the bytes are good, nothing is lost.
3. **The bytes come back and the checksum or the length is wrong both times**: the commit fails, the store fails, and before the writer stops it writes a **mark**: the file `wal/DAMAGED`, with the name of the log file, the record number and the byte range; written and flushed to the drive, the folder too, **before the store reports the failure**: before `Shared::failed` is set and before any caller gets the error. So nobody can see the failure and reopen the store while the mark is not yet there.
4. **`Store::open` refuses a store that has the mark**, as a writer and read-only. The error names the mark and says what an operator can do: keep the files (the log file is whole on disk but for the damaged bytes); or remove the mark, and the store then opens by today's rule of `Wal::open`: the damaged record ends its file, and the records after it are given up (a later file then does not go on at the next record number: a gap stops the replay).
5. **Where `open` looks.** A writer `open` takes the writer lock of the store folder first (`WriterLock::acquire` in `store.rs`: a lock of the operating system on `.magpie-writer.lock`, the first thing of a writer `open`, before anything is read or changed; commit `a3c7f83`). **Then it looks for the mark, before `Wal::open` and before anything else touches the log**; `Wal::open` looks again itself. A second writer is refused at the lock and has touched nothing. **A read-only open only reads the mark**, and refuses; it never writes or removes a file of the log folder. No code removes the mark. While the mark is there, no log file is deleted or cut.
6. **No promise that the damaged record comes back.** The promise is: an answered write is never dropped with no word, **as long as the mark could be written** (point 7).
7. If the mark itself cannot be written, the error of the store says so; the next `open` is then today's.
8. A store on S3: the mark is a local file of the writer; a reader on S3 sees commits only.

**`Durability::None`**: no record is written today (`Store::record`; **run**). A store that has or makes pieces then writes a **spool**.

| | The rule |
|---|---|
| Where | A folder of its own in the store folder: `spool/`. The same record and the same code as the log; no flush |
| A failed append (a full disk, a part of a record written) | The write is refused before it is answered (`submit` appends before it sends the message, as for the log). The store then fails: after a part of a record the place of the next one is not known. The same holds for the log of a store with references. **A caller that already waits is refused too**: `submit` looks at `Shared::failed` before it waits for the lock of the log (today), and a second time under that lock, right before it appends; a caller that got past the first look while another caller's append failed does not append after the part of a record and is not answered with success. Test: `inflight_submit_after_partial_append_is_refused`, for the log and for the spool |
| Cleanup | A file goes at the commit that holds its records. At `open` the folder is emptied **only after `WriterLock::acquire`**, as every other file change of a writer `open`: never by a read-only open, and a second writer is refused at the lock before it touches a file. (Version 6 found by a scratch test that a refused second writer had already run `Wal::open` in the live store's log folder. That is fixed in the product by the writer lock, commit `a3c7f83`, with four cases in `tests/second_writer.rs`.) |
| After a crash | The spool is thrown away: with no log, what was not committed is lost, as today. It is never replayed |
| S3 | It is not a file of an index: never uploaded |
| A bad checksum at a read-back | The commit and the store fail. No mark: nothing of it was promised over a restart |
| Cost | Each write is coded as JSON (one more buffer of the size of the batch, in `Store::record`, as with a log) and written to a file. No bound on the disk it takes but the commit. `magpie-server import` has `none` as its default. **Not measured**: gate 3a |

The review looked at one way to do without a spool ("no pointer to an owner that is not committed") and showed it is not enough: a pending span with new text of its own is deleted by the rebuild too. No way without a copy of the pending spans is designed.

### 3.9 The write log, commits, `next_piece`

- A log record holds the whole span. Nothing about pieces is in the log or in the traces index. `Undo`, `repair`, `finish_drop`, `finish_delete`, `finish_spans` get no new case.
- Everything of pieces is in the span index, and one store commit is one Tantivy commit of it. There is no commit inside a record. The snapshot and the commit points are published as today, with one number in both indexes.

### 3.10 The memory of the write path: what is true

Today (code read): a caller waits when `Shared::queued` plus its batch is over `max_queued_bytes`, but one batch goes in alone when the queue is empty, however large (`Store::submit`). A queued span counts its text, its error text and 4,096 bytes. When `apply` has taken a batch, its documents are Tantivy's. `uncommitted_bytes` starts a commit at `max_queued_bytes`; it does not count error text, attributes or events. A replay reads every record that is not committed into memory at once (`Wal::open`) and commits once at its end. The log has no limit of its size on disk.

**Version 6 changes none of this.** It adds:

| What | Bytes | The bound |
|---|---|---|
| In the queue | 24 for each piece, 16 for each cut text | Counted in the bytes of the queue |
| A reference for each pending span | 24 | With the fact of the span; `FACT_BYTES` grows by 24 |
| The tables of the traces that share | about 38 for each new piece | **Counted, not derived**: a middle piece has 256 bytes or more, but the last piece of a text can be shorter (`cut.rs`, `piece_end`), so "a share of the own text" is no hard bound. The hard bound is 65,536 entries for a trace; the tables of a commit are counted in `uncommitted_bytes` |
| The byte ranges of the spans of a batch | 16 for each span | With the message of the batch, until `apply` has done it |
| The coded batch for the spool, with `Durability::None` | the JSON of one batch, until it is appended | As the log has it with the other durabilities |
| A rebuild | one span whole (the largest of the hour); the resolver (5.1); no table | One rebuild at a time |
| The spool | on disk: the JSON of the writes that are not committed | Gone at the commit |

- **One oversized batch**: accepted as today. Its spans are read back one by one in a rebuild.
- **A replay**: as today, all records at once; then one commit with its rebuilds, one at a time.
- `Writer::text_bytes` (the merge limit, D42): no change; a rebuild does not count.

### 3.11 Merges

A recipe holds numbers of the store, never document numbers. A merge keeps the order of the values of a number column (F48). Owner and pointer can be in two segments for ever. A merge does not keep piece numbers in the order of the documents.

## 4. The cases, the sequences of the reviews, and the cost of the rules

### 4.1 Every case

| Case | What happens | Rebuild? |
|---|---|---|
| A span written again with the same input and a new output | From gate 3c: the input keeps its part. Gate 3b: the input counts as changed | 3c: no. 3b: yes, when a span points to the input; the hour is PLAIN after |
| A span whose output grows, and nothing points to the old output | Fresh numbers for the output; the old entries go | No |
| A span whose output grows, and another span quotes it | Hard case 1 at the first update that loses a pointed piece | Once; the hour is PLAIN after |
| An owner's text changed, a span points to a lost piece | Hard case 1 | Once |
| A span moves to another hour | The old hour: every text is lost (row 1 or 2). The new hour: a new span | Only when a span points into the old one |
| A span that only points, replaced | Nothing of it can be lost | No |
| A retry by `write`: the same span a second time | Two documents; the second points to the pieces of the first (POINTED) | No |
| Then an `upsert` of that id | Both copies are checked; the first copy's pieces are POINTED | Once |
| A retry by `upsert` with the same text, the trace shares | 3c: every text keeps its part. 3b: as a changed text | 3c: no |
| Any `upsert` in a trace that does not share | Row 2: one look in a word list when the old version owns pieces; else nothing | Only when the old hour still has a pointer to it |
| Two versions of one span in one commit | Each goes to the index in its turn; the second replaces the first as today | As the second |
| `delete_trace`, then new spans of the trace in one commit | As today; the trace is new: it shares | No |
| `delete_traces` (D46); a drop by hour (D40) | No code change: whole traces, whole hours. Both commit what is pending first | No |
| The option is off, the store has pieces | New texts are whole. An `upsert` is checked by row 1 or 2 | As above |
| A purge (`purge_deleted`) | Segments with dead documents are written again | No |
| A trace with more spans than `trace_cache_spans` | It is never in the cache: PLAIN for its writes from the commit after it grew over the limit | Only an old hour with pointers, once |
| The import (`upsert`, time order; D53) | New traces share. A second import over a store: the traces are not in the cache: row 2 | For each hour with a pointer that it replaces an owner of, once |

### 4.2 The sequences of the reviews

**N1.** One committed (t, s). `upsert(s, hour 1)`, then `write(s, hour 0)`. With no hard case: the delete of the upsert, the document of hour 1, the document of hour 0: two documents, as today (**run**). With a hard case (the old version is in hour 0 and B points to its piece): hour 0 is dirty; the delete is given; the document of hour 1 goes to the index; the `write` into hour 0 is not given to the index. At the commit `replaced` has s, so the old document is no final document; the pending fact of the `write` is. The rebuild deletes hour 0 and adds B and the new s of hour 0, whole. The document of hour 1 is of another hour: it stays.

**Finding 1 of the first review.** Owner O (piece A) at record N. One batch, N+1: a new B with A, a span Z of another trace, a new O without A. `apply`: B points to A and goes to the index; Z goes to the index; O: A is POINTED: dirty. At the commit of N+1 the final documents are B and the new O, both read back from the log, both written whole. One commit with the payload N+1 in both indexes.

**V3.** O owns input piece 2^56 - 1; P points to it; `next_piece` is 2^56. `upsert` O with the same input and a new output. Step 1 of 3.5: the numbers run out: the option acts as off. No text is kept. Row 1: the input is lost, its entry is POINTED: the hour is dirty. The rebuild writes O and P whole. P's text is right; nothing points to nothing.

**V6.** A trace with K spans in the cache (K is the limit), owner O and pointer P in hour 0. A new span in hour 1 makes it K + 1. The trace shares in this commit (it was known from its first span): the new span is planned as usual. At the end of the commit `FactCache::shrink` lets the trace go. Every later write finds it not in the cache: PLAIN, whole texts. Hour 0 keeps O and P as they are: correct. An `upsert` of O later: row 2: the look finds P's pointer: hour 0 is rebuilt, once. A drop that makes the trace small again does not make it share: it is not new.

### 4.3 What the rules cost

**The bytes of a stitch at every seam: 1.6.**

**The common agent pattern**: a parent written at its start, children that point to its input, the parent written again at its end with the same input and a new output.
- **Gate 3b (no text is kept): one rebuild of the hour, and the hour is PLAIN.** Correct, and the worst form for the size: such an hour has today's bytes. Gate 3b measures it.
- **From gate 3c: no hard case**, under the limits of 3.6. In the live scenario of the bench every span is written two times just so (`bench/magpie/src/main.rs`, `to_span_v`). **Estimate from the rule: 0 hard cases there while the traces share. Not measured.**

**What is lost, said plainly:**

| Case | What is lost |
|---|---|
| An hour that is changed after another span pointed into it | Its sharing, for good: one rebuild, then today's bytes for that hour |
| A trace that goes on after a restart, or after it left the cache, or that is too big for the cache | Sharing for all its later texts |
| A POINTED flag whose pointer is gone | A needless rebuild (the flag is never cleared) |
| A growing output that nobody points to | Nothing of the sharing. The whole span is cut, hashed and indexed again at each update, as today's `upsert` indexes it again |
| A span that crosses an hour | No pointer over the hour line |

**What one rebuild costs** (counts from the rule, not times): for an hour of n final documents: n documents given to the index, plus the documents of the hour that this commit gave to the index before the mark and that the delete kills. Each committed document is read once for itself; each pointer piece of it comes from the cache of the resolver or costs a read of its owner (5.1). The bytes put together are the bytes of the whole texts. A trace where each call holds its history has pointer pieces in the order of the square of its calls, until its table stops learning.

**To measure, with `pieces` on**, in gate 3b (no keep) and again in gate 3c:

| Run | What is counted |
|---|---|
| `PIECES=1 bench/magpie/run.sh small zstd9-b1048576 live` | upserts; texts kept; hard cases by row; trace hours rebuilt; documents written by a rebuild; the largest rebuild; the bytes of the texts of PLAIN hours; texts written whole because the trace does not share |
| `magpie-stress updates` | the same, and the commit time with and without a rebuild in it |
| `magpie-stress soak` | the same over hours, with a small cache: traces that leave it |
| The same live run with one close and reopen in its middle | what is written whole after a restart |
| `bench/import/run.sh` two times on one store | the rebuilds of a second import |

**Stop rule (gate 3c).** In the live scenario and in `updates`: more than 5% of the trace hours with a pointer end PLAIN, or more than 5% more span documents given to the index than upserts made, or a commit that takes more than two times as long with its rebuilds: stop, and design on paper first.

## 5. Reads through owners

### 5.1 The resolver of owners

One piece of code for `get_span`, `export`, a long preview, the scan search and the rebuild: **the resolver of one trace and hour**, on one searcher that it holds from its start to its end.

1. **The map**, made once: in each segment whose `started_at` range covers the hour, the list of the term `trace_id`; for each live document, its own runs (`p_in`, `p_out`). Columns only. The map: own run to document, 16 bytes for each run. One visit of the columns for each document of the trace and hour, once for a resolver.
2. **The bytes of a piece**: from a cache with a byte limit, else from the stored document of its owner: only the values that are asked for are copied out (a reader of chosen values, as `ParentOf` in `export.rs`), in doc store order when several are asked at once. **The requests are grouped by owner document**: all pieces that one text needs from one owner (and, in a rebuild, all that the document in work needs) are taken in ONE read of that owner and put where they go, also when the cache is smaller than one piece. So one owner is read once for a group, not once for each pointer piece ([A, B, A] from one owner is one read).
3. **Over the limit** the pieces used longest ago go. A piece that is asked for again is read again. The bound is on memory, not on reads.
4. A piece with no live owner is an **error** ("the store is damaged"), never a shorter text. After a purge a dead owner cannot be read: I1 gives a live one.

| Caller | Limit of the cache |
|---|---|
| `get_span`, a long preview, the writer's `stored_texts` | 4 MB for a call |
| `get_trace` | none needed (5.2) |
| `export` | 64 MB for the export |
| A rebuild | 32 MB |
| The scan search | 4 MB, for the batch in work (6.7) |

**The counts**, in `testing::WORK`, each apart:

| Count | What |
|---|---|
| Column visits | documents whose own runs were read for a map |
| Pointer-piece occurrences | pieces of recipes that are not own, after each run is opened to its numbers. One run can name 256 pieces of 256 owners |
| Owner documents asked for | for each text, the different owner documents of its pointer pieces |
| Cache misses | owner documents that were read from the doc store |
| Bytes put together | the bytes of the texts that were built |

**No rule says that owner reads are under the pointer runs** (version 5 said so; one run [1, 2] with two owners needs two reads). What the test `a_trace_of_100000_spans_work_count` holds: column visits are the documents of the hour, once for a resolver; cache misses are at most the owner documents asked for (this holds by the grouping above; `one_text_repeats_one_owner_beyond_cache` tests it with a cache of a few bytes); with a cache that holds the own text of the hour, cache misses are at most the documents of the hour; nothing is asked for a text with no pointer.

### 5.2 Each read call

| Call | Today (code read) | With pieces | Other documents read |
|---|---|---|---|
| `get_trace` (`query.rs`) | every stored document of the trace, in address order | **Two steps**: read every document of the trace in address order, as today, and keep the own values; then build each text from them. Every owner is one of these documents | **None** |
| `get_span` (`export.rs`) | one stored document | The document, a resolver, its owners | **Measured** in the bench, step 1d (`results/pieces-1d-TABLES.md` section 4): median 0 to 2, 99th percentile up to 90. Blocks unpacked and column visits: **OPEN** (gate 3b) |
| `trace_spans` | columns, and the parent id (`ParentOf`) | No change | None |
| `export` | a segment is opened at its earliest start; **a segment with no matching row is dropped at once** (`Export::open_segment`) | **Owners are looked for in a list of ALL segments of the commit, kept apart from the rows.** A segment leaves that list only when every row that starts in an hour it covers has been made into a line; not when `next_row` has only handed such a row out (`Export::chunk` builds the lines later) | **Not measured** |
| `search_query` with `preview_chars` up to 200 | one stored document for each row (D73) | **One stored document for each row** (5.3) | None |
| `search_query` with more than 200 | one whole stored document for each row | The owners of the pieces that hold the characters asked for | Counted |
| `find_traces`, `find_sessions`, `get_session` with previews up to 200 | from the summaries (D71) | No change | None |
| The same with more than 200 | one stored span for each text that is longer than the kept part (`trace_texts`, `stored_texts`) | That span and the owners of the pieces asked for | Counted |
| The writer's `stored_texts` (`commit_inner`) | one stored document | One stored document (5.3) | None |
| The writer's rebuild (3.7) | | Every committed document of the trace and hour, through one resolver on the last commit | Counted |

A PLAIN text and a text with no pointer are read as today: the resolver is not made for them.

### 5.3 The stored preview (in gate 3b, with the pointers)

**Rule: when a pointer piece starts inside the first 200 characters of a text (`KEPT_PREVIEW_CHARS`), the span stores those 200 characters in `pv_in` / `pv_out`.** Characters, not bytes. A pointer that starts at character 200 exactly needs none.

- `text_start` for 200 characters or fewer: from `pv_*` when it is there; else the own values hold them. So a page of 50 rows reads 50 stored documents, as today (2.9 to 6.2 ms, D74).
- **The bytes: to count in gate 3b** with `disk::parts`, on all seven data sets. **Estimate of the most it can be**: 200 characters for each text with a pointer, before compression: 271,853 such texts on `small` (`results/pieces-1f-small.json`), so under 4.8% of raw before zstd. Stop rule: more than 0.3 points of raw on a data set: look at that data set before gate 4.

## 6. Search in the store

`Store::build` (`query.rs`) makes one Tantivy query that gives span documents. That stays.

### 6.1 What `build` makes for `text`

| The text | No segment has an `r_piece` term | Gates 3b and 3c (pointers, no fast search) | From gate 4 |
|---|---|---|---|
| One word | today's query, the same code | today's query on the own text OR the scan search (6.6) | `Word` (6.2) |
| A phrase; each part of `words` | today's | the same | `PiecePhrase` (6.3) |
| `contains` / `prefix`, one word | today's | the same | `Within` (6.4) |
| `contains` / `prefix`, several words | today's | the same | the scan search; from gate 5: 6.5 |
| `errorText` | today's | today's (`error` is not cut) | today's |

- The query words come from the plain analyzer (`tokenize`), as today. The guard and the size limit of 2.3 are checked in `build`.
- **The text condition goes last in the AND**: Tantivy does not ask the second query for a segment where the first has no document (F51).
- Piece numbers are `u64` in every part of the search (the bench has `u32`).

### 6.2 One word: `Word` (from `join.rs`, timed in F59)

The union of four lists. The list of a word in `input` and its list in `w_in` never share a span (I2). When the two lengths of a text field sum to the segment: "all documents". A count with no deleted document in the segment and the word in one text field only: the sum. A count goes through `Weight::count` (Tantivy 0.27, `src/collector/count_collector.rs`). **Timed** (F59, bench): the list of a word at 0.99 to 1.18 times today; the count of a word in most spans from 376 times today to 0.5; the count of a rare word still 1.17 to 2.10 times (microseconds each): **OPEN**.

### 6.3 A phrase: `PiecePhrase` (from `one.rs`)

One `Query`. Its `Weight` holds the searcher. For a segment X the answer is A, B, C, and for a long phrase D:

| Part | What | Other segments it reads |
|---|---|---|
| A | The plain match in the own text of X (`input`, `output`). Every whole text is here | None |
| B | A match of A in a span of a segment Y, inside pieces `lo ..= hi` of one own run with no gap between them: the spans of X in the list `r_piece = lo` whose recipe names the run | Y: the segments that OWN a number X points to |
| C | **The plain phrase query on the stitches of X itself** (`x_in`, `x_out`), today's `PhraseQuery`. A span with a match is an answer | **None.** Every span has the stitches of its own seams |
| D | A phrase of 10 positions or more: the spans of X with every word in the own text or in W and a pointer, that are not in A or B, are tested against their recipes; the pieces are read in the text of their owners (`Pass::field`, `walk`, `side`). Needs the owner of a piece by its number (6.7) | Y, as B |

- **Why C is sound**: a stitch holds real words of the span's text at their true order. Its slot has 32 positions and a stitch at most 16, so the words of two slots are 17 positions apart or more: a phrase of 9 positions or fewer cannot match over two slots (tested in the bench: `stay.rs`, `the_slots_of_stitches`). For a longer phrase C is not asked.
- **Why A, B, C are all answers for 9 positions or fewer.** A middle piece has 8 positions or more (C2), so such a phrase lies in one piece or over one border. In one piece: A for the owner, B for the pointers. Over a border: a glued pair gives A and B; else it is a seam of the span, and the span's own stitch holds the 8 positions on both sides (I3): C.
- **What is gone against version 5**: the search of a stitch in another segment, the two pieces of a stitch from its slot and the recipe, the list `r_piece` of the second piece, the test "x right before y". Finding N2 has no place here.
- **Each word at each place is a requirement of its own** (the variants of a JSON escape at one position), as `PhraseQuery::new_with_offset` has it today.
- Piece numbers are `u64`.
- A document of Y that B or D reads can be dead: sound (1.5). An answer is checked by the collector.
- The memory of one search is one cell for each segment, not one lock. What a search keeps of Y is reserved in the reader budget (6.7).
- No `pointed_owner`: the pieces of every match in a cut text are looked up (one read of `o_in`). **Not measured** without it.
- **Timed for this shape in the bench**, step 1e (F57: a stitch at every seam, the stitches searched in the same segment): phrase kinds at 0.10 to 1.44 times today for the list, 0.07 to 1.56 for the count. The store's search is not timed.

### 6.4 `contains` and `prefix` with one word: `Within`

Not the bench's `Inside` as it is: that one has `.*letters.*` for every query (`join.rs`, `Inside::new`), so `prefix("fund")` would find `refund`.

- The pattern is the one `contains::query` makes today for one word: letters before only for `contains`, letters after for both, none for a word that no longer word can hold (`closed`).
- For each text field: one walk of the word list of the text field with the automaton of that pattern. A word that matches gives its list there, and one look-up gives its list in the words field. The words that only the words field of the segment has are kept by the reader (6.7) and tested with the same automaton.
- **Timed for the walk in the bench** (F59, `contains` only): 0.84 to 1.00 times today. `prefix`: not in the bench.

### 6.5 `contains` and `prefix` with several words (gate 5)

Not in the bench. The design: the phrase search with a pattern at each (offset, word).
- For a field of a segment, a pattern is opened to the words of that field's word list that match it. Then the match with positions is the one of A, with a union of lists at a place. A, B, C and D take (span, start positions) from it. C opens the patterns on the word lists of `x_in` / `x_out`; D on the words fields too.
- **The limit, as Tantivy counts it** (0.27, `regex_phrase_weight.rs`, `phrase_scorer`): the patterns are opened in their order; the words of ALL patterns of one field query are summed, a pattern that comes twice counts twice; over `MAX_WORDS` (16,384): `InvalidQuery` with today's text; a pattern with no word ends the field with no answer before a later pattern is counted. The store counts the same way for each field it opens the patterns on.
- With pieces a word list of a segment can be shorter than today's, so the limit can stop a query less often than today, never more often. `inside_a_word_limit` must still pass.
- Until gate 5: the scan search.

### 6.6 The scan search: exact, slow, the reference

For one part of a text condition and one text field:
- today's query on the own text of the spans, OR
- **every span that has a pointer in that field** (`r_in` has a value), with no filter by words: its whole text is built (5.1), put into a small index in memory with today's schema and analyzer, and **today's query** is run on it (`PhraseQuery`, `RegexQuery`, `RegexPhraseQuery`, as `build` makes them today).

So the rule of a match is today's code, for every mode. A pointer-only text `refund policy` is found by `contains("fund pol")` and by `prefix("ref")`, and not by `prefix("fund")`.

Three uses: (1) the search of gates 3b and 3c; (2) the reference of the fast search in the model test (`testing::SCAN_SEARCH`): the same store, the same queries, the same answers; (3) the way out for a target segment when the reader budget has no room (6.7). It reads a stored span for each span with a pointer: counted (`testing::WORK`).

One limit of the reference: the word limit of 6.5 is per segment today; a small index in memory has fewer words. A query that is refused for the limit is compared by its error, not by its answer.

### 6.7 The reader state of a segment, and its budget

| Part | Made from | Bytes |
|---|---|---|
| The range of the numbers its spans own | **one pass over `p_in`, `p_out`: the smallest start and the largest END of a run** | 16 |
| Are its own numbers in the order of its documents | the same pass | 1 |
| The range of the numbers its spans point to | the first and the last term of `r_piece` | 16 |
| Has W, has stitches, for each text field | "the word list is not empty" | 4 |
| The pieces its spans point to: one bit for each number of that range | one walk of the word list of `r_piece` | the range / 8: known before it is made |
| The words that only its words field has, for each text field | one look-up for each word of the words field | **Not known before it is made.** The word list on disk is a compressed list: the review made 1,000 words of 204 bytes that take 527 bytes there and 220,384 bytes as a list in memory |

- **A function of one segment**, made when a text query first needs the part. Nothing is done at a commit or in `on_commit`.

**The budget: 64 MB for a store** (a constant; an option when someone needs it). **It counts bytes that are really allocated**, by reservation.

1. **Reserve before each allocation, for what is allocated.** A part of known size: its size. A list that grows (the words list, the map of a resolver, the matches of a search): the reservation grows before the list does, in steps, and counts the capacity of the container and of each element, not the bytes of the source. A part that cannot get its next step is thrown away, and its bytes go back.
2. **A part is counted until the last holder lets go**: the cache, and each running query that uses it. The lease of a query lives as long as the query, also when a commit has replaced the searcher meanwhile. So the count is of what is allocated and of the leases of running queries, never of what a cache lists.
3. **What a search keeps for itself** (the matches of the segments Y for B, the owners for D) is reserved in the same counter: at most 16 MB for a search; over it, its entries used longest ago go and are made again.
4. **When a reservation of the fast search does not fit**: first the parts that no query holds go, the one used longest ago first. Still no room: **the query makes nothing and does not wait. It answers for its target segment X with the scan search**, whether the part that does not fit is of X or of a source segment Y. A scan of Y would not give the answers of X.
5. **The scan search has a rule of its own, and no number of it comes from a measurement: one scan batch at a time for a store.**
   - One lock of the store. A scan takes it for ONE batch and lets it go after the batch: the small index of the batch (6.6) is thrown away before the lock goes.
   - **A batch is closed by the bytes of its texts**: the texts of the candidates are built one after the other, and their bytes are counted as they are built, BEFORE one of them is given to the small index. A text is taken into the batch only when the count with it stays at or under 4 MB: a text that would pass 4 MB closes the batch BEFORE it and is the first text of the next batch (it is built once and waits there; so at most one more text than the batch exists at a time). **A text over 4 MB is a batch alone.** (The short review of version 7: "closed when the count reaches 4 MB" let two texts of 3 MB into one batch.)
   - So at any moment a store has at most one batch in work: at most 4 MB of text, or one text, with its small index, one resolver (the map of one trace and hour, a cache of 4 MB) and the result of the segment (one bit for each document).
   - **The scan is not under the 64 MB count.** How many bytes the small index of one batch takes is not promised by a number: Tantivy gives none (`index_writer.rs`: a writer adds a document and looks at its memory after). What is promised: one batch at a time, however many queries and segments scan. Gate 3b-1 measures the bytes of batches of the same text size and of different kinds (few words many times, many different words, Han, escape variants, one text over the batch size, a large map) and writes them down; a result that is too large makes the batch size smaller, it does not change the rule.
6. **The scan lock is fair: first come, first served** (a queue of the waiting batches; a worker that ends a batch goes to the end of the queue before its next batch). Without it a query can wait for ever while others keep coming. Test: `a_waiting_scan_gets_its_turn` (gate 3b-1). **A scan waits for the scan lock only.** It reserves nothing in the 64 MB count, so it never waits for a lease. The holder of the lock is a batch in work, which always ends: **no scan waits for a release that cannot come**, also when nothing else runs and the map of its trace is very large (finding V5).
7. **One query that falls back in several segments at once** (the segments of one query are searched on the search threads: `Store::run`, `query.rs`): each of its segment workers takes the scan lock for its own batches, one batch at a time. A worker that waits holds no lock, and the worker that scans needs nothing from the waiting ones: the leases of the query (the cells of Y it filled before) are not asked for by a scan. So the workers of one query go one after the other through the lock, and the query ends. Before a worker starts to scan it lets go of the parts that only it holds. Test: `parallel_segment_fallback_releases_query_leases`.
8. **Two searches at once.** Q1 holds the state of A. Q2 needs B and no room can be freed: Q2 makes nothing in the count and scans its target, batch by batch under the scan lock. Q1 is not touched. Two queries that want the same part: one makes it, the other waits for that one cell and reserves nothing twice.
9. No query ever gives a part of the answer.
10. **An operation of the fast search larger than the whole budget** (one part that alone is over 64 MB) is not made: its target is scanned (point 4).

- **How many bytes one scan batch takes: OPEN, and not a part of the rule** (point 5).
- Plain reads (`get_span`, `get_trace`, `export`, a preview) are not under this budget: they have the limits of 5.1 and never wait.
- **What it costs to make a part: OPEN.** To measure on the 10 M store: the first phrase after a merge.
- **Deleted documents**: the state counts them. A bit can say "maybe": time, never an answer.
- **The owner of a piece by its number** (D of 6.3): numbers in order: a binary search in the column. Not in order: among the spans of the trace of the span that is tested, once for each trace of a search. A text that an `upsert` keeps puts old numbers into a new document. **Not measured.**
- **Read-only stores and the S3 reader**: the same state and the same budget. On S3 a walk of a word list is a range read: **not measured**.

### 6.8 Lists, aggregates

- **Lists that stop early** (D36): the same collector. The answer of a segment needs the plain matches of the segments Y (B and D of 6.3): with segments in time order, its neighbours. Kept for the search.
- **Aggregates with a text filter**: `GroupSum` over the same query; on the search threads each segment has its own cell.
- A text condition never goes into `delete_query` (no searcher there). Today none does.
- An export with a text filter keeps the whole searcher (the query holds it).

## 7. Crash safety

- **Every commit is an ordinary commit of whole records.** A rebuild is a part of it.
- **A crash in the middle of a rebuild, or anywhere before the span commit**: the span index is at the commit before (`remove_unfinished`). If the traces commit was made, `open` takes it back (`repair`); that commit of the traces index alone deletes no log file that a later record is in. Then the replay.
- **The log** keeps whole spans, masked. A replay sends each record through `prepare_spans` and `apply`, in the order of the log, with references into the log files; then `open` commits, with its rebuilds. A replay does not normalize, price or mask again.
- **Claim: after a replay of a whole log I1 to I3 hold and every text reads back equal.** At the last commit C the invariants hold. Nothing of the crashed run after C is in the index. In the replay every trace that the index holds does not share: its new texts are whole (no pointer, no seam: nothing to prove), and an `upsert` is checked by row 2 of 3.7 against C or marks its hour dirty; a rebuild gives a PLAIN hour from any correct start. A trace that is new in the replay shares, with a table that starts empty and is exact. So the result is a correct store. Its owners and numbers can differ from the run that crashed; the numbers that run gave after C were never committed.
- **This proof needs an intact log.** A log file with a cut or damaged record after a crash: `Wal::open` ends that file there and goes on with later files that continue at the next record number, as today (3.8); the store opens as a prefix of the accepted writes (`tear_log`, `torn_record_does_not_hide_later_log_files`). A record that the running writer finds damaged: the mark of 3.8.
- **`next_piece`** is in the payload of every commit of both indexes; `open` reads it from the span index.
- **An error or a panic in a rebuild**: an error fails the commit before the traces commit; the store refuses every write (D68). A panic is caught by the guard of the writer loop (`Panicked` in `Writer::run`), which wakes the callers. Both need tests of their own: today's test hook panics in `apply` only.
- **The commit points that `on_commit` gets, the read-only stores and S3**: every commit has one `wal_seq` in both indexes, as today.

## 8. Privacy and masking

**Masking (D77).** `Mask::span` runs in `Store::add` before the log record and before the cut. The pieces, the hashes, W, the stitches, the stored previews, the log records and the spool hold masked text. A span that a rebuild reads back is the masked span; nothing masks it again.

**Deletes: the scope is today's scope, no wider and no narrower.**

| Place | Today (`Store::purge_deleted`, `store/delete.rs`) | With pieces |
|---|---|---|
| The local files of the store | After `purge_deleted` returns `segments_with_deleted` 0, no file holds a document deleted before the call. Three limits: files are unlinked, not overwritten; a read-only store in another process and a running query hold old files for a moment; copies outside the folder are not touched | **The same.** Every piece, pointer, stitch, word of W and stored preview is a field of a span document of one trace. A piece is never shared between two traces |
| The write log | A log file goes at the first commit that holds all its records; `purge_deleted` commits first | The same. **One case more: a store with the mark `wal/DAMAGED` keeps its log files until an operator acts** |
| The spool (`Durability::None`, a store with pieces) | | One new file kind, with the rule of the log: it holds the spans that are not committed and goes at the commit; a new writer empties its folder. `purge_deleted` commits first |
| Objects on S3 | Old objects stay until no kept manifest names them and `gc_grace` has passed (`crates/s3/src/writer.rs`, `gc`) | The same. The spool and the mark are never uploaded |
| The block cache of an S3 reader | Old blocks stay until they are the ones used longest ago | The same |
| The memory of the writer | | The tables: hashes and numbers, no text. References: places in files |
| The memory of a reader | | The words of a segment (6.7): they go with the segment |

**Pieces add no place where the text of a deleted user can stay after a purge.** The proof is the test that reads every local file: `the_bytes_are_gone_after_a_purge` (`tests/delete.rs`), with pieces on and the cases of 12.3, also with `Durability::None` (the spool folder is read too).

An old version that an `upsert` replaced, and the old documents of a rebuild, stay in their segments as dead documents until a merge or a purge, as a replaced span does today.

## 9. The switch

- **`Options::pieces: bool`, default false, per open.** It says if this writer makes pointers. Not a part of the file format (D69). The value can change between two opens.
- **`next_piece > 0` says "this store has pieces".** Then reads, searches and the rules of 3.7 handle them, with the option on or off. Off: every new text is whole, and nothing is hashed. A store that has pieces or makes them keeps references, and with `Durability::None` a spool.
- **`testing::CUT_TEXTS` and `MAGPIE_TESTING_CUT_TEXTS` go away in gate 3b.** The library reads no environment variable. `magpie-stress` gets `--pieces` and gives it to its children; `bench/magpie/run.sh` gets `PIECES=1`; Node and Python have the option (`bindings/node/src/lib.rs`, `bindings/python/src/lib.rs`); the server gets a flag `--pieces`.
- **The whole test suites with every store making pointers**: a cargo feature `pieces-default` that makes `Options::default().pieces` true. **A release must refuse it**: the two release workflows (`node-release.yml`, `python-release.yml`) and the publish check of the crate get a step that fails when the built library says the feature is on; `ci.yml` has a job that proves the step fails with the feature. (As `planted-bugs` in `crates/server/Cargo.toml`: never in a release.) Gate 1.

## 10. S3 mode and read-only stores

- The new fields are in the same segment files. The manifest, the lease, the cleanup and the upload (D61 to D65) do not change.
- A read-only store (D26, `Follow`, `Pinned`) sees both indexes at one commit. Every commit is an ordinary one, so the two checks of "the same `wal_seq`" (`Commits::note`, `Follow`) mean what they mean today.
- A read of one span can read ranges of other segments; a phrase reads the lists of `r_piece` and of the stitches. On a cold store that is more requests: **not measured**.
- A rebuild reads from the writer's local disk.

## 11. Memory: every bound

| What | The bound | When it is reached |
|---|---|---|
| The write path | Today's (3.10), plus the rows below | |
| The table of a trace | 65,536 entries (about 2.5 MB, **estimate**). Hard, also inside one batch | It stops learning: later pieces are own. Nothing is removed |
| The tables of the traces of one commit | counted in `uncommitted_bytes` | A commit |
| All tables in the cache | A piece counts as an eighth of a span against `trace_cache_spans` (500,000) in `FactCache` | The trace used longest ago leaves the cache; it is PLAIN from then on |
| The piece part of a span fact | about 28 bytes for each cut text (**estimate**) | Goes with the fact |
| A reference | 24 bytes for each pending span | Goes at the commit |
| A rebuild | one span whole; the resolver: 16 bytes for each own run of the hour and a cache of 32 MB | One rebuild at a time, on the writer thread |
| The reader state of a store, with what running queries hold and what is being made | 64 MB, by reservation of what is allocated (6.7) | The target segment is scanned |
| The scan search | one batch at a time for a store: at most 4 MB of text or one text, its small index, one resolver. Not a number of bytes (6.7, point 5) | The next batch waits for the lock |
| What one search keeps | 16 MB, inside the 64 MB | Its oldest entries go and are made again |
| The resolver of a plain read | 4 MB of cache for a call, 64 MB for an export; its map is 16 bytes for each own run of the trace and hour | The pieces used longest ago go; they are read again |
| The spool (disk) | the JSON of the writes that are not committed; no other limit | Gone at the commit |

A bound that is reached costs time or space, never an answer and never knowledge that a later `upsert` needs.

## 12. The tests that make it done

### 12.1 The model test (`crates/core/tests/model.rs`)

The reference of the answers (`matches`, `phrase_in`, `State`) knows nothing of pieces and does not change. `tear_log` and `torn_record_does_not_hide_later_log_files` do not change. With `pieces` on every answer must be the answer of today. After every commit and every reopen:

1. **Texts**: `get_trace`, `get_span` and `export` against `State`.
2. **I1, I2, I3** from a test-only list of the index (`testing::pieces_of`: for every live span and text field the recipe, the own run, the slots with a stitch, the words of W; made by reading the index, not the table). I3 is checked for each span alone: every seam of its recipes has its slot.
3. **The fast search against the scan search** (from gate 4): each text query of the case two times on the same store, the same answers.
4. **Floors**: a store that makes no pointer passes 1 to 3. A seed fails under a floor of: pointer pieces, stitches, hard cases of each row of 3.7, rebuilds, spans read back from the log, texts written whole because the trace does not share, and from gate 3c texts kept.
5. **A forced rebuild changes nothing** (from gate 3a-2): in seeds of their own a test hook marks hours dirty at random; the answers, the texts, the summaries, the saved sums and the session rows are those of the reference. **And by document**: a control store gets the same writes with no rebuild and no cut; every span has the same stored values in the same order, the same value in every column (`trace_num` too) and the same terms, counts and positions in every indexed field, for a span that was pending at its rebuild and for one that was committed.

The shapes the generator must make, with a count printed and a floor:
- a text that starts with an earlier text of the trace; the same block twice in one text; the input of one span as the output of another; a run of repeats under 512 bytes;
- a pointer text whose W is empty; a text of pointers only; one pointer run whose pieces have several owners;
- a phrase inside an own run, inside a pointer piece, over a glued pair, over a seam, over a seam that an earlier span has too, over a gap, of 10 positions or more over two seams;
- an `upsert` with the same input and a new output (the parent pattern); with a changed text that nothing points to; with a changed text that a span points to; with its pieces in a new order; in another hour, earlier and later;
- an output that grows over several commits, with and without a span that quotes it;
- writes to an hour after it is PLAIN: new spans, upserts, a second copy of an id and an `upsert` of it, many times;
- two versions of a span in one commit; a pointer, another trace and the owner's update in one batch; `upsert(s, hour 1)` then `write(s, hour 0)`, and the other order;
- `delete_trace` and then new spans of the trace in one commit;
- a trace over two hours with the same text in both; a drop that cuts it; negative times; times at the two ends of `i64`;
- a reopen between an owner and its pointers; after a reopen new spans of an old trace (whole), an `upsert` of a span that nothing points to (no rebuild) and of one that is pointed to (a rebuild); a reopen with the option off, then upserts;
- each durability (`None`: the spool); one batch larger than `max_queued_bytes` with a hard case in it;
- big traces (`testing::BIG_TRACE_SPANS` at 1, 6, 256); `indexing_threads` 4; a small table limit (`testing::TABLE_LIMIT`); a small trace cache, so that a trace leaves it while it is updated, and a trace that grows over it;
- merges that change the order of the documents; dead owners with no merge;
- pair scripts, Han and JSON escapes next to a cut.

### 12.2 The tests the reviews asked for, by name

| Test | Where | What it does |
|---|---|---|
| `a_bad_checksum_at_read_back_marks_the_store` | `tests/pieces.rs` | V1: two answered writes with `Durability::Disk`; a byte of the first record is changed on disk; a forced rebuild reads it. The commit fails; the store refuses writes; `wal/DAMAGED` is there and names the record; the log file is still on disk with every byte of the second record; `Store::open`, as a writer and read-only, is refused with an error that names the mark; no file of the log folder changed by these opens |
| `a_marked_store_opens_after_the_mark_is_removed` | `tests/pieces.rs` | After the test above the mark is removed: the store opens by today's rule of `Wal::open` (the damaged record ends its file; what is after it is given up) |
| `a_transient_read_failure_replays` | `tests/pieces.rs` | A test hook makes the read call fail two times; the bytes on disk are good. The commit and the store fail, there is no mark, the next open replays every answered write |
| `pending_rebuild_keeps_trace_num` | `tests/pieces.rs` | R1: a forced rebuild of an hour with pending spans only, and of one with committed and pending spans, in two traces. Every rebuilt document has the trace number of its summary. `find_traces` with a text condition on a span finds both traces; a drop takes the right spans; after a reopen and a purge |
| `exhaustion_survives_a_reopen` | `tests/pieces.rs` | R4: `next_piece` one under 2^56 (a test hook); a span that needs two numbers: it is written whole and the counter is 2^56. After a commit and a reopen a span that needs one number is written whole too |
| `inflight_submit_after_partial_append_is_refused` | `tests/pieces.rs` | (The failed state is set WHILE the lock of the log is still held, by the code that sees the append fail, and the lock is freed after that: set later, a second caller could get the lock in between and append after the cut record. Today the error leaves the locked part of `submit` first, `store.rs`: change that order.) Two callers; a test hook holds the second one between its first look at the failed state and the lock of the log, and makes the append of the first one fail after a part of a record. The second is refused and appends nothing. For the log and for the spool |
| `one_text_repeats_one_owner_beyond_cache` | `tests/pieces.rs` | One owner with pieces A and B; a text [A, B, A]; a cache smaller than one piece: one owner document is read, the text is right |
| `scan_batches_are_closed_by_text_bytes`, `parallel_segment_fallback_releases_query_leases` | `tests/pieces.rs` | R2: a small batch size (a test hook): no batch has more text than the size but a batch of one text; a hook counts the batches in work: never two in a store. One query with several segments that all fall back, on the search threads, with cells of Y filled before: it ends and its answers are those of the scan |
| `failed_keep_has_no_side_effects` | `tests/pieces.rs` | Gate 3c: a keep that fails at the last piece, and a span with one kept text and one hard text: the table, the flags and `next_piece` are as before the span |
| `rebuild_preserves_exact_cost_columns` | `tests/pieces.rs` | V2: spans whose three costs do not come back through a float (4300341406454789 nano-dollars is one), a forced rebuild with no logical update. The three cost columns and the stored values are the same integers; a sum by a scan of the spans, a sum from the saved rows, the summary and the session row agree; after a reopen and after a purge |
| `kept_owner_at_piece_number_exhaustion` | `tests/pieces.rs` | V3: `next_piece` set just under 2^56 by a test hook; an owner with a pointed input is written again with the same input and a new output. Then `get_span`, `export`, every search kind, a purge: every text is right |
| `compressed_dictionary_reservation_counts_live_capacity` | `tests/pieces.rs` | V4: 1,000 words of 204 bytes with one start of 200 bytes, only in the words field. The bytes reserved for the words list are at least the capacity of the list in memory |
| `scan_workspace_larger_than_budget` | `tests/pieces.rs` | V5: a small budget (`testing::STATE_BUDGET`) and a trace and hour whose map alone is larger. One scan, nothing else running: it takes the scan lock at once and ends (a test hook shows that it did not wait). Then a query that filled cells of Y and falls back: it scans and ends while it holds them. Then a query on an old searcher over a commit |
| `two_searches_under_one_budget`, `a_source_segment_over_the_budget` | `tests/pieces.rs` | Two searches held on two segments by a test hook: the allocated bytes of the state (counted by the test from the real capacities) never pass the budget, and both answers are right. Y alone over the budget while X fits: the answers of X are those of the scan |
| `crossing_trace_cache_limit` | `tests/pieces.rs` | V6: a small trace cache; a trace with an owner and a pointer in hour 0 grows over the limit with a span in hour 1. The next writes are whole (no piece column). Hour 0 reads and searches right. An `upsert` of the owner rebuilds hour 0, once |
| `uncached_plain_trace_never_restarts_sharing` | `tests/pieces.rs` | V6: after the trace left the cache: two new spans with the same long text: two whole texts, no pointer. The same after a reopen, and after a drop that makes the trace small again |
| `one_pointer_run_crosses_many_owners` | `tests/pieces.rs` | V7: A owns piece 1, B owns piece 2, P has the run [1, 2]; a resolver cache of a few bytes; documents in an order with P first. Two owner documents are asked for and two are read; the text is right |
| `a_trace_of_100000_spans_work_count` | `magpie-stress bigtrace-work` | One rebuild of one hour of 100,000 spans. Gate 3a (no pointer): column visits and documents read are the documents; no owner is asked for. Gate 3b: the counts of 5.1 with a small and with a large cache: the rules of 5.1 |
| `rebuild_extreme_timestamp_hours` | `tests/pieces.rs` | Spans at `i64::MIN`, just above it, at -1, 0, just under `i64::MAX` and at it; a forced rebuild of each of their hours: only the documents of that hour are written again |
| `second_writer_cannot_clear_spool`, `spool_full_disk_before_ack`, `spool_cleanup_after_kill`, `an_interrupted_spool_record` | `tests/pieces.rs`, a child process | A second open of a live store with `Durability::None` leaves every spool file as it is, and a rebuild of the live store still reads them. An append that fails (a test hook) refuses the write before it is answered, and the store fails. After a kill the next writer empties the folder and replays nothing. A part of a record at the end of the spool is never read as a span |
| `log_rotation_with_a_queued_tail`, `repair_keeps_the_references` | `tests/pieces.rs` | A commit while a later batch is in the queue: the references of that batch are read in the next commit's rebuild. A crash between the two commits, then a replay with a forced rebuild: every reference of the replay is read |
| `upsert_then_write_in_two_hours` | `tests/pieces.rs` | N1: both orders, with and without a dirty hour; the documents, the summary, the saved sums, the session row; after the commit, a replay, a purge |
| `a_batch_with_a_pointer_another_trace_and_an_owner_update` | `magpie-stress crash`, and a child-process test | Killed between the two commits. After the reopen: spans, summaries, saved sums, sessions, a read-only open, the commit points that `on_commit` got. Again with two dirty hours in one batch |
| `two_copies_of_one_span_id_survive_a_rebuild` | `tests/pieces.rs` | The two documents, all their fields, the sums; after a reopen; after a purge |
| `plain_is_the_end` | `tests/pieces.rs` | A hard update makes an hour PLAIN; then many times `write` a copy of an id, commit, `upsert` it; and new spans with repeated text. "Trace hours rebuilt" stays at 1, and no document of the hour has a piece column |
| `an_upsert_after_the_table_is_full` | `tests/pieces.rs` | A small table limit: an owner and a pointer, then many pieces, then the owner again unchanged, and changed; then spans from after the stop place. I1 and the exact text of the pointer span |
| `error_heavy_batches`, `one_oversized_batch_and_a_rebuild`, `a_replay_with_a_rebuild` | `tests/pieces.rs` | Counts of the writer (references, spans read back, the largest span in a rebuild), never a footprint and never a time |
| `a_filtered_export_needs_an_owner_it_does_not_match` | `tests/export.rs` | A filter that matches a pointer span and not its owner; the owner in a segment with no matching row; the owner with a later start than the pointer; an owner whose segment the export has passed while a row of its hour is not yet a line. The lines are the lines of a store that cut nothing |
| `pointer_only_refund_policy`, `escape_variants_at_one_position` | `tests/pieces.rs`, both searches | `contains("fund pol")` and `prefix("ref")` find it; `prefix("fund")` does not. A query with a JSON escape against today's query |
| `an_own_only_text_in_a_new_order` | `tests/pieces.rs` | I3 at once; then a span that names the pieces; phrases over the border |
| `a_long_live_run_and_a_dead_run_with_a_larger_start` | `tests/pieces.rs` | With a pointer to the end of the long run in another segment |
| `one_batch_over_the_table_limit` | `tests/pieces.rs` | One batch with more pieces than the limit; then upserts of spans from before and after the stop place |
| `fifty_rows_with_an_own_han_start_and_a_pointer` | `tests/previews.rs` | 50 stored documents read for the page. Also a pointer that starts at character 199, 200 and 201 |
| `the_limit_counts_all_patterns` | `tests/pieces.rs` | Gate 5 |
| `an_equal_hash_is_not_an_equal_piece` | `tests/pieces.rs` | The hook: in one batch two pieces; over two batches the written-down behaviour; unequal lengths: two pieces. The same for the hash of a text |
| `piece_numbers_above_u32` | `tests/pieces.rs` | A store whose `next_piece` starts above `u32::MAX`: writes, reads, every search kind |
| `a_panic_in_a_rebuild`, `a_read_error_in_a_rebuild` | `tests/pieces.rs` | A caller that waits for room is woken; the store refuses writes; a reopen replays and is correct |
| `a_hole_of_63_64_65`, `long_words_on_both_sides_of_a_seam`, `a_release_refuses_the_test_feature` | gate 1, as in version 4 | |

### 12.3 Privacy and masking

`the_bytes_are_gone_after_a_purge` with `pieces` on, for each durability. The secret is: in an own piece; in a piece that other spans point to; at a cut; in a piece of an old version that an `upsert` replaced; in a document that a rebuild wrote again and its old copy; a word only in W; a word only in a stitch; in a stored preview; in a span that was in the spool when the delete came. After the delete, `purge_deleted` returns `segments_with_deleted` 0, and the folders of the log and of the spool are read too.

`nothing_private_reaches_the_store` (`tests/mask.rs`) with `pieces` on: the same places, and the spool. The planted bugs of `results/planted-bugs-anu46.jsonl` again, and two new: the cut runs before the mask; a span read back from the log is masked a second time.

### 12.4 The others

`testdata/query-examples.json` through Node, Python and the server with `pieces` on. `bench/magpie/run.sh dev zstd9-b1048576` and `... live` with `PIECES=1`. `tests/previews.rs`, `tests/export.rs`. `magpie-stress crash --pieces` (disk, os, `--big-from 2`), with kill points of its own inside a rebuild (after its delete; between two of its adds); `bigtrace`, `bigtrace-work`. S3: `S3_TESTS=require cargo test --release -p magpie-server --test s3` with `pieces` on, and `s3-planted.sh`.

## 13. The build order

After each gate every test is green, `Options::pieces` is off by default, and **a store with pieces on is correct**. Planted bugs go into `results/planted-bugs-anu72-step3.jsonl`; after a change of the generator, plant them again. A timed run is on a quiet machine, on AC power, back to back.

Gates 1 and 2 are the text of version 4 (another agent builds them). Then: 3a in two changes, 3b in two changes, 3c, 4, 5, 6.

**What decisions 1 to 4 took out of the gates.** 3b: no set of stitched seams, no RELIED, no list of first stitches on the facts, no SINCE table, no count of rebuilds, no rebuild with a table (a rebuild writes whole texts). 3c: the keep rule has nothing to do for stitches. 4: no search of a stitch in another segment.

### Gate 1. Schema 11 and helpers. No pointer, no change of behaviour

- **Built**: schema 11 (four fields). The gap of 64, the guard, the size limit as its own number. The hash of a piece and of a text, with the hook. `testing::pieces_of`. The feature `pieces-default` and the release check. A unit test that a value given as tokens keeps its positions in a store field.
- **Tests**: all of today's, with the test switch off and on. `a_hole_of_63_64_65`, `long_words_on_both_sides_of_a_seam` (on hand-made documents), `a_release_refuses_the_test_feature`.
- **Planted bugs**: the guard counts positions that are not distinct; the guard allows 64; the size limit follows the gap; the hash has no length; the hash has no hour.
- **Measured**: the store bytes of `small` and `heavy` against `main` (the four empty fields). Timed: `bench/magpie/run.sh small zstd9-b1048576` against `main`.
- **Stop rule**: a load or a query more than 5% slower, or a store more than 0.1 point larger.
- **Built (2026-12-01, F60, D90 to D92, D95).** Schema 11, the gap of 64 and the guard, the size limit as its own number, `cut::PieceHasher` with the hook `testing::PIECE_HASH`, `testing::pieces_of`, the feature `pieces-default` with `.github/release-check.sh`, the test of a value given as tokens. The store is 0.0008 points larger on `small` and 0.046 on `dev` (3 MB of raw). 12 planted bugs, all caught. **Not timed**: `results/anu72-step3/timed.sh`. What differs: the hasher is not called by the write path (no table yet); `an_equal_hash_is_not_an_equal_piece` is there in its form for the helper (`cut::tests::the_identity_of_a_piece`); a cut text still has `r_in` (2.2 is not built); the bytes are of `small` and `dev`; the feature also turns the cut switch on; the crate has no publish workflow, so its check is the mode `--manifests` of the script.

### Gate 2. The scan search, every piece still own

- **Built**: the scan search (6.6), behind `testing::SCAN_SEARCH`. With the switch on EVERY span with a cut text is a candidate, so the scan answers alone. Step 2's test switch still makes the cut texts.
- **Tests**: every text query of the model test two times, today's search and the scan search: the same answers, for each mode and for `errorText`. `pointer_only_refund_policy` and `escape_variants_at_one_position` in their form with no pointer.
- **Planted bugs**: the scan drops the end bytes; it joins two values with a space; it takes the analyzer of the field for the query; `prefix` is run as `contains`; a candidate is left out when a query word is not in its word list.
- **Measured**: nothing timed. The count of stored spans read.
- **Stop rule**: one answer that differs from today's: stop.
- **Built (2026-12-01, F60, D93, D94, D96).** `crates/core/src/scan.rs`, behind `testing::SCAN_SEARCH`. No answer differed: the model test asks every text query two times (about 5,000 text conditions in `model_cut`, of them about 2,700 with a scan that read a stored span), the whole core suite, the server, the packages, the benchmark answers and the crash test ran with the scan on, and the 11 queries of the count on `small` (914,622 cut texts) agree. 13 planted bugs, all caught. What differs: the count of what the scan read is for each store (`testing::scan_read`), not in `testing::WORK`; the bugs "drops the end bytes" and "joins two values with a space" change no answer and are caught only by that count; one small index (a batch) takes the texts of a segment that fit in 4 MB together, not one text: a text that would pass 4 MB closes the batch before it, and a text over 4 MB is a batch alone (the rule of version 7, 6.7 point 5; the first code closed a batch after the text that reached 4 MB, a second review found it, test `scan_batches_are_closed_by_text_bytes`); the scan reads no dead document.

### Gate 3a. References, the spool and the rebuild, with every piece still own

No pointer yet: step 2's test switch still makes the cut texts, and every piece is own. Two changes, each reviewed alone.

**Change 3a-1. References and the spool. No rebuild yet.**
- **Built**: the byte range and the checksum of each span in a log record (the checked `u32` helper); `Wal::append` gives the place; the reference on each pending span; the read-back of one span with a handle of its own; the retry, the mark `wal/DAMAGED` (written and flushed before the failure is reported), and the check of the mark: a writer `open` after `WriterLock::acquire` and before `Wal::open`, a read-only open as a read only, and in `Wal::open`. The second look at the failed state in `submit`, under the lock of the log. The spool for `Durability::None`: its folder, the failed append, the cleanup after `WriterLock::acquire`. **Needs the writer lock of the product first (commit `a3c7f83`).** A test-only call that reads every pending span back.
- **Tests**: **read-back equivalence**: in the model test, before each commit, every pending span is read back by its reference and is equal to the span that `apply` got (every field, the costs bit for bit), for each durability, for one oversized batch, and in a replay. `a_bad_checksum_at_read_back_marks_the_store`, `a_marked_store_opens_after_the_mark_is_removed`, `a_transient_read_failure_replays`, `tear_log` and `torn_record_does_not_hide_later_log_files` unchanged. `inflight_submit_after_partial_append_is_refused`. `log_rotation_with_a_queued_tail`, `repair_keeps_the_references`. The four spool tests. The checked length at `u32::MAX` and one more.
- **Planted bugs**: a reference points to the record, not to the span; the checksum of a span read back is not checked; the read uses the handle that appends; a reference into a file that `committed` already deleted (the file of a queued tail is deleted with the commit before it); the mark is written and not flushed; `open` looks for the mark after `Wal::open`; a read-only open ignores the mark; a failed read call writes the mark; with `Durability::None` no spool is written; the spool is replayed at `open`; a second writer that is refused empties the spool; a span read back is masked again, or its cost is settled again.
- **Measured**: timed against `main`, the switch on and off: the load of `small` and `heavy` (the reference and the coding of a record span by span), and `bench/import/run.sh` with `Durability::None` (the spool).
- **Stop rules**: a span read back that differs: stop. A load more than 5% slower, or an import with the spool more than 10% slower: stop and look for a cheaper copy of the pending spans, on paper first.
- **Built (2026-12-02, F62, D98 to D110). Timed** (`results/anu72-step3/timed-3a1.sh`, `results/anu72-step3-timed-3a1/`): with the switch off nothing is slower (0.98 to 1.00); with the cut on, `small` 1.013 with the spool and 1.000 with a log, the import with the spool 0.991; **`heavy` with the spool 1.053: over the rule of 5%**. The spool costs what a record of the write log costs on `main` (time and peak memory); the cheaper copy is a cheaper record (`Wal::encode`), ANU-80, before gate 3b (D110). `wal.rs`: the reference (`Ref`, 24 bytes), a record of spans made span by span with the same bytes, the place from `append`, the places of a replay, `ReadBack`, the mark, the spool; `store.rs`: the reference on the fact of each pending span, `read_span`, the mark at `open`, `Front::append`. The stop rule on the read-back: the first run of the model test found a span that differed (`attributes: null` was `Some(null)` for the writer and `None` in the record; the document is the same); `Span::normalize` now makes it not set, and no span differed after that (about 2,500 spans compared in `model_small` and about 2,300 in `model_cut`, one run each). 28 planted bugs, all caught on the final code (the first run caught 27, and the check was made stronger). All suites green in the three modes. Two bugs of `main` found and fixed, each seen to fail first: an append that fails did not fail the store (the next record was lost at the next open); a failed store still committed on its timer (a part of an answered write was lost). What differs: only a store that has or makes pieces keeps references and a spool (3.2; a plain import writes no spool); the tests are in `tests/references.rs`; there is no forced rebuild yet, so the tests read back through `testing::read_back` and the check `testing::READ_BACK`, which compares inside the store (the commit of a replay is inside `open`); a file that is gone or cut is damage too; the mark finds the record number by a walk over the headers; the reference is one pointer on the fact (`FACT_BYTES` did not change); the spool holds records of spans only; the rule of the failed append holds for every store with a log; a replay finds the places by a walk over the record with the plain reader of `serde_json`. The full list: F62.
- **After the review of change 3a-1 (2026-12-02, F62 "After the review", D105, D106): four findings, all closed, each with a test that was seen to fail.** (1) The first code turned the feature `raw_value` of `serde_json` on: an accepted span with one reserved key came back changed from a replay, in every build. The feature is out, and the store now reads the JSON values of a span the same way in every build (`json.rs`): `magpie-server` had the same feature on in `main`, through axum. (2) Wrong bytes in one try of a read-back leave the mark, whatever the other try did. (3) A writer open that cannot empty the spool fails; a commit that cannot delete a log file says so. (4) The read-back check ties the expected span to its own place in the batch. 38 planted bugs.
- **After the second review (2026-12-02, F62 "after the second review", D105, D107): do not merge again, all points closed, each with a test that was seen to fail.** The old reader of JSON was still at three ways in (the JSON text columns of a LangSmith run, the spans of the Node package, the body of `/v1/scores`): one rule for the repo now, with the helpers of the engine. A span nested deeper than the reader of a log record goes was accepted and the store did not open after a crash (also on `main`, and the same for a delete by a deep filter): one depth rule where data comes in, 64 levels, not asked at a replay. The crash test writes attributes and events with the reserved keys. 50 planted bugs, all caught.
- **After the third review (2026-12-02, F62 "after the third review", D107): one P2 and two P3, closed.** A very deep value that Rust code builds (a filter of 20,000 `not`, a span with 200,000 lists in each other) ended the process, also on `main`: the depth rule is now one count for every filter and every JSON value that enters the engine, made on the value with a loop before anything that calls itself, the same for a query and a delete. The write log now reads a record of up to 200 levels (a delete by 64 levels of `and` is 132). 17 planted bugs of the depth rule, all caught (the script has 61).
- **After the fourth review (2026-12-02, F62 "after the fourth review", D107 to D109): three faults, closed.** The reader of 200 levels that the round before gave the write log was built without a request, was reviewed, was found unsafe (it stopped the process at `open` on a small stack; it opened a span whose events then read back as none) and is OUT. The rule now fits the reader: a span has at most 64 levels, a filter at most 32, and no log record is deeper than 100 levels of JSON (measured: 68 and 69). The log is read on a thread with a set stack. The depth rule comes before every other return of a call.

**Change 3a-2. The dirty mark and the rebuild, forced, with every piece own.**
- **Built**: the dirty set of a pending trace; "a write to a dirty hour is not given to the index"; the rebuild in `commit_inner` (3.7): the final documents from the facts of the whole trace, one delete of the trace and hour with open ends at the ends of time, the physical copy of a committed document, a pending span through `to_doc` with no cutter, the texts whole. A test hook (`testing::DIRTY`) that marks hours dirty: all of them, or by a seed. The counts of 3.7 and 5.1.
- **Tests**: check 5 of 12.1 (a forced rebuild changes nothing; every stored value, column and term of every rebuilt document against the control store), with the switch on and off. `pending_rebuild_keeps_trace_num`. `rebuild_preserves_exact_cost_columns`. `rebuild_extreme_timestamp_hours`. `upsert_then_write_in_two_hours` (the hard case by the hook). `two_copies_of_one_span_id_survive_a_rebuild`. `error_heavy_batches`, `one_oversized_batch_and_a_rebuild`, `a_replay_with_a_rebuild`. `a_panic_in_a_rebuild`, `a_read_error_in_a_rebuild`. `a_trace_of_100000_spans_work_count` (no pointer). The crash test with forced rebuilds and its kill points, for each durability. `the_bytes_are_gone_after_a_purge` and `nothing_private_reaches_the_store` with forced rebuilds and the spool. The export of a store with forced rebuilds: the same bytes as without.
- **Planted bugs**:

| # | Bug | Caught by |
|---|---|---|
| 1 | A rebuild reads one document for each span id | `two_copies_of_one_span_id_survive_a_rebuild` |
| 2 | A rebuild leaves out the pending spans of the hour | model, check 5 |
| 3 | A rebuild adds a committed document whose span id is in `replaced` | `upsert_then_write_in_two_hours`; model |
| 4 | The delete of a rebuild is given after its adds | model, check 5 |
| 5 | The delete of a rebuild has no hour (it kills the trace) | `upsert_then_write_in_two_hours` |
| 6 | The hour of the delete is a closed range (it takes the first millisecond of the next hour), or it overflows at the ends of `i64` | `rebuild_extreme_timestamp_hours`; model with two hours |
| 7 | A committed document goes through `from_doc` and `to_doc` | `rebuild_preserves_exact_cost_columns` |
| 8 | A field that is not stored is left out of the copy (`trace_num`, `has_error`, `total_tokens`, ...) | model: a filter or a sum on that field after a forced rebuild |
| 9 | A rebuild moves the saved sums, the summary or a session row, or calls `Facts::take` for a span that stays | model (sums) |
| 10 | A rebuild counts its documents in `Writer::spans` or `text_bytes` | a test of the commit payload |
| 11 | A write to a dirty hour is also given to the index after the delete of the rebuild | model, check 5: a span two times |
| 12 | After a `delete_trace` a rebuild adds the committed documents again | model |
| 13 | The resolver of a rebuild reads the searcher of the new commit, or leaves out an owner that is in `replaced` | gate 3b: model |
| 14 | Two marks of one hour give two rebuilds in one commit | the count "trace hours rebuilt" |
| 15 | A pending span that a rebuild writes again gets no `trace_num`, or a new one | `pending_rebuild_keeps_trace_num`; check 5 by document |
| 16 | The copy of a committed document also copies `r_in_end` or `pv_in` | check 5 by document; a text with end bytes reads back with them two times |

- **Measured**: counted: `magpie-scale segments` after an import with no rebuild (must be as today), and "segments that cover one moment" with rebuilds forced for one trace in a hundred, against the same run where those traces get a plain `upsert` of one old span each (what today does to the time order); the work count of 100,000 spans; the time of one rebuild of 100,000 spans (a rough clock: for the direction only). What the overlap costs is not measured in this gate.
- **Stop rules**: a store after a forced rebuild that differs from the store without: stop. "Segments that cover one moment" above 1.0 with no rebuild: stop. With forced rebuilds, more than 1.1 times the value of the run with plain upserts: stop and write the rebuilt documents in an order and at a place of their own, on paper first.
- **Built (2026-12-02, F63, D111 to D119). Counted, not timed.** `store.rs`: the dirty hours of a pending trace (`PendingTrace::dirty`), "a write to a dirty hour is not given to the index" (`Writer::apply`), the rebuild at the start of `commit_inner` (`Writer::rebuild`: the committed documents of the hour by document from one searcher of the last commit, one delete of the trace and hour with open ends at the ends of `i64`, the physical copy `copy_document`, a pending span read back by its reference and written through `to_doc` with no cutter and with `PendingTrace::num`), the hook `testing::DIRTY` (all, or by a seed), the counts (`testing::REBUILD_DONE`). No store with a forced rebuild differed from its control store in a read, a document or a commit payload, in any run of F63. "Segments that cover one moment": 1.0 with no rebuild; 1.995 with rebuilds forced for one trace in a hundred and 1.995 with plain upserts of one old span of the same traces (2,000,000 spans): the stop rule is not met. One rebuild of one hour of 100,000 spans: 100,000 column visits, 100,000 stored documents read, one pending span read back. The crash test with forced rebuilds and kill points inside a rebuild: 7 runs of 20 kills, no answered write lost with a write log. 31 planted bugs, all caught (the 15 of the table; 13 is of gate 3b).
- **Gate 3b does not merge before `a_long_preview_takes_the_same_copy_after_a_rebuild` passes (ANU-82, D118).** The review of part 1 (another model) found the code of the rebuild sound and one thing to fix, which is a weakness of `main` that a rebuild shows: the long preview of a trace with two documents of one span id that have different texts. It is not fixed in this change (the rebuild runs only behind the test hook); the test that shows it is in the repo, ignored, and was seen to fail.
- **What differs from the design.** (1) The tests are in `tests/rebuild.rs` (and the compare of documents in `tests/shared/documents.rs`), not in `tests/pieces.rs`. (2) The counts are a list of their own (`testing::REBUILD_DONE`, 11 names, and `rebuild_counts` for one store), not in `testing::WORK`, as change 3a-1 did for the read-back. (3) The counts that need the table or the resolver are not there: the hard cases by row, texts kept, texts written whole because the trace does not share, pointer-piece occurrences, owner documents asked for, cache misses. In their place: the marks of the hook, copies and pending spans apart, writes not given to the index, the largest pending span, rebuilds in a replay. (4) The hook marks the hour of the span that is written, when the writer thread takes it; it cannot mark an hour that gets no write. (5) `PendingTrace::dirty` is a map from the hour to the place of the write that made the mark, not a set: the count "given to the index and then deleted" needs the place. (6) The two texts of a committed document are put together from its own values (`Fields::text`): there is no resolver before gate 3b, and every piece is own. (7) The model test compares trace numbers with the control store only for stores with no commit timer (a trace that is deleted and written again keeps its number only when no commit came between); every other value is compared for every seed. (8) A document of a store with the cut on that was not rebuilt still has pieces: it is compared with the control's in its whole form; a document with no pieces as it is. (9) `a_trace_of_100000_spans_work_count` is `magpie-stress bigtrace-work --rebuild`; "no owner is asked for" has no count that could move. (10) The kill points of the crash test are an abort of the child at a place (`testing::ABORT_IN_REBUILD`), not a kill from outside. (11) "After an import with no rebuild" was counted on a store that the scale tool loads in time order, not on `bench/import` (its data is in random time order). (12) Three tests more than the list: a rebuild after a `delete_trace`, the seed of the hook, the copy list against the schema; and two for ANU-82. (13) Bug 16 of the table is planted for `r_in_end` and `r_out_end`; no writer makes `pv_in` before gate 3b.

### Gate 3b. Pointers, with the conservative rule

**Gate 3b does not merge before the test `a_long_preview_takes_the_same_copy_after_a_rebuild` (`crates/core/tests/rebuild.rs`, ignored today) passes (ANU-82, D118).** (2026-12-02: it passes since gate T, and is not ignored any more; F66.) A preview of more than 200 characters takes the first live document of a span id in the order of the index, and a rebuild changes that order: with two live documents of one span id that have different texts, the long preview of a trace changes after a rebuild (F63, "A weakness of `main`"). With pointers on, a hard case is a normal write, so a rebuild is one too. The rule that picks one of several documents of a span id is the subject of ANU-82.

**Gate 3b also does not merge before the purge test covers a stored piece (F63, the limit of Privacy).** `the_bytes_are_gone_after_a_purge` must commit its documents with the cut on and the dirty mark off, check that a secret is in a stored piece and next to a cut, then mark, rebuild, delete and purge, and find the secret in no file. Today it marks before the first write, so it stores no piece. **Met (2026-12-02):** the new test `the_bytes_of_stored_pieces_are_gone_after_a_purge` (`crates/core/tests/delete.rs`) does this, for `Os`, `Disk` and `None`; `the_bytes_are_gone_after_a_purge` is unchanged (F63, the note after its limit).

`Options::pieces` becomes real. Two changes.

**Change 3b-1. Reads through owners, against hand-made documents. The pointer writer is still off.**
- **Built**: the resolver (5.1) and every read through it (5.2): `get_span`, `get_trace` in two steps, the export with its list of all segments, `text_start` with the stored preview, the writer's `stored_texts`, the resolver in the rebuild. The scan search over spans with a pointer, one batch at a time for a store (6.7, points 5 to 7). A test-only writer that makes documents with pointers, stitches, W and previews by hand (as the fixtures of gate 1).
- **Tests**: on hand-made stores: every read call against the whole texts; `one_pointer_run_crosses_many_owners`; `a_filtered_export_needs_an_owner_it_does_not_match`; `fifty_rows_with_an_own_han_start_and_a_pointer`; a damaged store (a pointer with no owner) gives an error, not a short text; `scan_workspace_larger_than_budget`; `scan_batches_are_closed_by_text_bytes`; `parallel_segment_fallback_releases_query_leases`; `one_text_repeats_one_owner_beyond_cache`; `pointer_only_refund_policy`, `escape_variants_at_one_position` with the scan; a forced rebuild of a hand-made hour with pointers gives whole texts.
- **Planted bugs**: a read takes a deleted document as the owner; the resolver visits the columns of the trace for each text; the export drops an owner segment that has no matching row, or one that starts later, or lets a segment go when its row was only handed out; the preview is taken from a pointer's owner when `pv_*` is there; the limit of the preview is counted in bytes; the scan leaves out a span whose W is empty; a scan waits when nothing is held.
- **Measured**: stored documents read, column visits, cache misses and MB unpacked for `get_span` and for the page of 50, on hand-made stores of the shape of `real-lmcache` (rough: the real numbers come in 3b-2). The bytes of scan batches of one text size and of different kinds (6.7, point 5): written down, not a bound.

- **Built (2026-12-02, F67, D150 to D157). Counted, not timed.** `owners.rs`: the resolver of 5.1 (the map of a trace and hour from columns once for a resolver; the owner reads grouped by the document in work; a cache with a byte limit; a piece with no live owner is an error); every read of 5.2 through it (`get_span`, `get_trace` in two steps, the export with its list of all segments that own a piece, `text_start` with the stored preview, the writer's `stored_texts`, the copy order of lists, the resolver in the rebuild); `scan.rs`: the scan search over spans with a pointer, wrapped always, one batch at a time for a store by a lock of tickets (6.7, points 5 to 7); `hand.rs`: the writer by hand, behind the test feature `test-pieces-by-hand`. 15 tests, each against a control store with whole texts; all but the test of the writer itself failed before. 11 planted bugs, all caught (the 7 of the list, bug 13 of 3a-2, and three more). The counts on a store of the shape of `real-lmcache` and the bytes of a scan batch by kind: F67. **What differs from the design**: "a text has a pointer" is a recipe that is not its own run, because the cut of build step 2 writes the recipe of every cut text (D150); the scan wraps the query always (D151); the owner reads are grouped by document (D152); the tests are in `tests/owners.rs` (the gate-2 forms stay in `tests/pieces.rs`); `scan_workspace_larger_than_budget` and `parallel_segment_fallback_releases_query_leases` have no budget and no cells (gate 4); `a_waiting_scan_gets_its_turn` is added (6.7 point 6); the batch size stays 4 MiB, measured 16 to 63 MB in use for a batch of 4 MB of text, OPEN (D157).

**Change 3b-2. The pointer writer, the previews and the scan search together.**
- **Built**: the test switch and the variable go. "A trace shares only while the writer has known it from its first span" (3.4). The table. The plan of a span in `apply` (3.5): the guard of the numbers, pointers, the copy rule, W, **a stitch at every seam**, the stored preview. **The conservative rule: no text is kept; every replaced text is lost; every doubt is dirty** (3.7); a rebuilt hour is PLAIN. The search: today's query on the own text OR the scan search over the spans with a pointer.
- **Tests**: 12.1 (checks 1, 2, 4, 5), every test of 12.2 that needs no fast search and no kept text, 12.3, 12.4.
- **Planted bugs**:

| # | Bug | Caught by |
|---|---|---|
| 1 | A replaced text that a span points to gets fresh numbers and its hour is not dirty | model, I1 |
| 2 | POINTED is not set for a pointer of the same commit | model, I1 |
| 3 | A span that moves to another hour leaves its old hour clean | model, with a drop |
| 4 | The table outlives `delete_trace` | model |
| 5 | A trace that was not in the cache makes a pointer | `uncached_plain_trace_never_restarts_sharing` |
| 6 | On a miss the look in the word list of `r_piece` is left out | model with a reopen, I1 |
| 7 | A pending fact of a dirty hour is looked up in the index as an old committed version | model: two upserts of one span in one commit, the hour dirty |
| 8 | A missing entry below the stop place is taken as "no pointer" | `an_upsert_after_the_table_is_full` |
| 9 | The table grows over its limit inside one batch | `one_batch_over_the_table_limit` |
| 10 | A new text points to a piece of the version it replaces | `an_own_only_text_in_a_new_order`; model, I1 |
| 11 | The table of an hour is kept when the hour gets dirty | model, I1 |
| 12 | A PLAIN hour gets a piece column | `plain_is_the_end` |
| 13 | An `upsert` of a span id with two copies checks one copy | model |
| 14 | No gap between two own runs | model (a phrase over a gap) |
| 15 | W has all words, or only those of the first pointer | model, I2 |
| 16 | A seam gets no stitch when an earlier span has the same seam (the rule of step 1f) | model, I3 |
| 17 | A glued pair of two pointers gets no check of GLUED (two pieces of two owners with numbers that follow each other get no stitch) | model, I3 |
| 18 | The preview is stored only when the text starts with a pointer | `fifty_rows_with_an_own_han_start_and_a_pointer` |
| 19 | A table hit in the same batch does not compare bytes | `an_equal_hash_is_not_an_equal_piece` |
| 20 | With the option off, or after the numbers ran out, a text is cut | `kept_owner_at_piece_number_exhaustion`; a test of the option |
| 21 | `r_in` is left out for a text with a pointer to the span itself | model, texts |

- **Measured**: **the store bytes of all seven data sets from a real store**, by field (`disk::parts`): the stitches at every seam (the estimate of 1.6), the stored previews, no recipe for an own text, the cost of no rule 2. The counts of 4.3 with no kept text. `magpie-scale segments` after the live scenario and after an import. Stored documents read, column visits and MB unpacked for `get_span` and for the page of 50. Timed, pieces on against off: the load of `small`, `heavy`, `real-lmcache`, and the peak memory of each (`phys_footprint`).
- **Stop rules**: a text that does not read back, or an answer that differs: stop. A load (with no `upsert`) more than 20% slower or peak memory more than 25% up: find the cause before gate 3c. **A store that is not smaller than today on one of the seven data sets: stop, and first measure where its bytes are**, with `disk::parts` and the counts of this gate: the share of the hours that ended PLAIN and of the traces that did not share (by bytes of text, not by count), the stored previews, W, the stitches, and what the missing rule 2 of the cut costs on that data set. **The remedy follows the largest part**, on paper first. One stitch for the first seam (section 14, "later") is the remedy only when the stitches are the largest part: **a shared stitch cannot win back a byte of an hour that is PLAIN**, and before gate 3c the parent pattern makes hours PLAIN. The stored previews: 5.3.
- **Built (2026-12-02, F68, D158 to D166). Counted, not timed.** `plan.rs`: the table of a trace (hours with a table or PLAIN, POINTED, GLUED, the stop place) and the plan of a text (steps 5 to 8 of 3.5: the identity with the compare of bytes in a batch, the copy rule, the numbers, the gap, the recipe only with a pointer, `r_piece`, W, a stitch at every seam, the stored preview by characters); `Writer::apply`: the guard of the numbers, the sharing rule of 3.4, the conservative rule of 3.7 (row 1 by the table in the version's own hour, row 2 by the index, every doubt dirty and PLAIN), the plan or a whole text; `Options::pieces` is real and the test switch and its variables are gone. The review of 3b-1 first (a plain text next to a text with pointers; no list of batches in a store; D157). **Measured on real stores: smaller on all seven data sets** (on / off: `real-lmcache` 0.191, the full history of `real-swe-smith` 0.256, `heavy` 0.593, `real-swe-smith` 0.870, `real-lmcache-new` 0.909, `real-wildchat` 0.984, `small` 0.994); every export the same as with pieces off, every checked answer right: **the stop rule is not hit**. W is the largest new part (35 MB on `small`, where pieces win 57 MB of the text index). The loads made no PLAIN hour; after the extra loads (updates in a new process) about a tenth of the text bytes is in PLAIN hours. A `get_span` with a pointer reads 2 to 17 stored documents on average (at most 107), a page of 50 with previews of 200 characters reads no owner, one count of the scan held 23 to 39 MB. Tests: `tests/pointers.rs` (22), the model's checks 2 and 4 with the shapes of pointers, the purge and the mask with pointers; 23 planted bugs of this table (17 and 18 needed a test each in a second round, 3 needed one before) and the 22 of masking (12.3), all caught. **What differs from the design**: the tests are in `tests/pointers.rs` (D164); entries for copies and hits with other bytes (D158); no POINTED for a pointer to the span itself (D159); row 2 skipped in a store that never made a piece, and no row for a pending version of a dirty hour (D163); planted bug 2 is of the batch, not the commit; 7 is caught by a count and 8 by a unit test (no path makes it in 3b-2). Not measured: `magpie-scale segments` after the live scenario and an import, the cost of no rule 2. Timed: OPEN for the main session.

### Gate 3c. A text that did not change keeps its part

- **Built**: 3.6, with the trial that leaves no trace (`failed_keep_has_no_side_effects`), and "texts kept" in the counts.
- **Tests**: the model shapes of 12.1 with their floors (texts kept; the cases of the table in 3.6 where it does not apply). `kept_owner_at_piece_number_exhaustion` with a kept text in reach. `an_equal_hash_is_not_an_equal_piece` for the hash of a text.
- **Planted bugs**: a text is kept when only its entries agree (no hash of the text): a test with two texts that differ in a copy; a text is kept with two live copies; over an hour line; in a trace that does not share; a kept text gets only its numbers and not its values, its W or its stitches again; the guard of the numbers runs after the keep; a text is kept in an hour that is dirty.
- **Measured**: the counts of 4.3 again, in the live scenario, `updates`, `soak`, a restart, a second import. Timed: the live scenario and `updates`, pieces on against off.
- **Stop rule**: 4.3.
- **Built (2026-12-03, F75, D240 to D245). Counted, not timed.** `plan.rs`: the hash of a text (`CutText::hash`) kept in the table for each text it learned whole (`Table::texts`, D240); `trial` (3.6 point 3 on a list of its own: nothing changes, no number is taken) and `keep` (the trial put in; the values, W, stitches and preview made again); the plan split into `classify`, `numbers`, `finish`, the plans unchanged. `Writer::apply`: the candidates (one live copy with its piece part known, the span's own hour, a trace that shares, the option on after the guard), not lost by row 1; their trials after every other hard case of the span, in a clean hour; a failed trial loses its run, and the trials run again; kept texts first (D241). Counts 20 to 23 (D243). **The stop rule of 4.3 is not hit**: in the live scenario of `small` 0 trace hours end PLAIN (before: 71,423 of 90,524, 78.9%), 0 documents written by a rebuild (before: 0.247 per upsert), 329,457 texts kept; in `magpie-stress updates` 0 (before: 12.3% of the trace hours, 0.081 per upsert); no commit has a rebuild, so its time is not compared (not timed). The live store is 0.942 of the store with pieces off (0.970 before) and its export is the same, line for line. A second import over a store (after a reopen no trace shares, 3.4) is as before: 87.8% of its trace hours end PLAIN. Planted bugs: 13 of 3c, 12 caught (bug 8, the compare of the whole old text in one batch, and bug 11, no `adopt`, since the review), 1 with no path of its own (D244: a keep in a dirty hour, held by `make_plain`); the bugs of 3b-2 and D170 again on this code (F75). **What differs from the design**: the hash on the table, not on `SpanFact` (D240); a text of pointers only is planned again, not kept; the tests in `tests/pointers.rs` and `plan::tests` (D164); no count of a text in another hour (D243); the measurement tools of D245.

### Gate 3d. A trace that was not in the cache learns its table again (PAPER, PROPOSED: D246 to D249)

**Why.** 3.4 makes a trace that was not in the writer's cache PLAIN for its new writes: after a restart, after it left the cache, and on a second import. F75 measured the cost: a second import of `small` makes 87.8% of the trace hours PLAIN and writes 93.3% of the text again whole (row 2 finds a pointer for 144,705 upserts), and 3.6 cannot help, because the trace has no table. Decision of the main session (2026-12-03): rebuild the writer's table of such a trace from its committed documents when the trace gets new writes. Nothing of this is built.

**The rule (D246).** At the first write of a commit to a trace that is not new, not deleted in this commit and not in the cache (3.4: today it does not share), in a store that ever made a piece (`next_piece > 0`) and with the option on: the writer reads the trace's live documents from the last commit (`Writer::view`, one searcher for the whole load) and makes (a) the facts of its spans with their piece parts KNOWN, from the columns, and (b) one table for each hour of the trace. The facts and the tables go into the cache, and the trace shares from this write on, as a trace known from its first span. Pending writes of this commit to the trace: none yet (it is the first). A replay at `open` loads nothing (as today: a recovery path).

**What the table gets (D247), from the index only** (columns, the stored own values, the end bytes; nothing new on disk, no hash stored: D92):

| Part | From | Rule |
|---|---|---|
| An entry for each own number | `p_in`, `p_out` (runs), the stored own values in order | `id = hasher.piece(hour, bytes of the value)`: the same identity a write of now gives the same bytes. `at`: none (not in memory: the hash is trusted, 3.3). A number owned by two live documents, or a pointer with no live owner: the trace does not share (a doubt, as today), and the error of 5.1 is not raised by the writer |
| `by_id` | the entries | identity -> the lowest live own number with it (a copy of 3b-2 has an identity too: a later pointer to it is to a live owner, so I1 holds) |
| POINTED | the recipes (`r_in`, `r_out`) of the other documents | a number in the recipe of another DOCUMENT than its owner: POINTED (two copies of a span id point to each other: POINTED, as a write of today sets it over two batches); a number in its own document's other text: not (D159) |
| GLUED | the gap bits of `o_in`, `o_out` | n is GLUED when n and n + 1 are own pieces of one text with no gap between them |
| `texts` (3.6) | the recipe, the identities, the end bytes (`r_in_end`, `r_out_end`) | the hash of each text with own pieces, by its first own number |
| The facts | the columns, as `committed_facts` reads them today | with `SpanFact::pieces` known: an `upsert` of the trace then goes to row 1 (no look in the index) and 3.6 can keep its text |

**What stays as today (D248).** (1) An hour of the trace with a live text of 256 bytes or more that has no piece (written whole: rebuilt, or written while the trace did not share) is PLAIN: no table, new texts there are whole (so "a trace hour is rebuilt at most once" still holds for such hours). (2) A trace whose own pieces pass `TABLE_LIMIT`, or whose span count is over `trace_cache_spans` (it never fits the cache), or whose stored own text is over 64 MiB (the budget of one load), is not loaded: it does not share, as today. (3) Any doubt in the load (a number with two owners, a pointer with no owner, a stored value that cannot be read): the trace does not share, as today; a store that is damaged is found by the reads (5.1), not by the writer.

**Memory (D249).** The tables of a loaded trace are the tables of a trace known from its first span: at most `TABLE_LIMIT` (65,536) entries for the trace over all its hours, about 38 bytes each with the index by identity (3.4, an estimate from the structs), and at most one `texts` entry (24 bytes and the map's room) for each own run: about 2.5 MB at the limit, then the trace is not loaded. They are counted in the weight of the cache as today (an eighth of a span for each entry, 3.4) and go when the trace leaves it. While one trace loads: its facts (as `committed_facts` holds them today, at the commit), ONE stored document at a time, and the doc store's block cache of the reader (`doc_cache_blocks`: four blocks of 1 MiB at the default). No other memory grows.

**The read cost per trace (D249).** One look of the term `trace_id` in each segment, the columns of each live document of the trace (today `committed_facts` reads them at the commit: they move earlier, they are not read twice), and the stored document of each span with own pieces: its block unpacked once (the documents of a trace are mostly in one or a few 1 MiB blocks; a whole trace with `get_trace` takes 0.3 to 0.5 ms, F50), and its own text hashed once (two SipHash passes). So a load costs about one `get_trace` of the trace, ON THE WRITER THREAD, which is the critical path of a load with pieces (F69). **Estimate, not measured:** a second import of `small` loads 90,000 traces: about 27 to 45 s more writer time at 0.3 to 0.5 ms each, against a load of the same data with pieces of about 18 to 20 s (the timed loads of F68 and F69). That is the first thing to measure; the counts to add: traces loaded, documents read, bytes hashed, traces not loaded and why.

**What the reviews must look at.** The writer must never point to a piece whose owner is not live: the load takes only live documents of ONE searcher, and no write of the commit came before it. The identity of a loaded piece must be the identity that a write of now makes (the same hasher, the same hour, the stored masked bytes: the cut and the mask run on the caller's thread before the log, D77, so the stored bytes are the bytes a new write cuts). The load must not make a hard case of row 2 for the write that triggered it: the trace's versions are in the loaded facts, so row 1 decides.

**Tests (when built).** A reopen between an owner and its pointers, then the parent pattern: kept, no rebuild; a second import of a chat and of `small` (counts as in F75): trace hours rebuilt at most 5%; a trace that left the cache, then an `upsert` of a pointed owner with the same text: kept; with a changed text: row 1, one rebuild; a loaded trace with a copy, a pointer to the span itself, two copies of a span id, an hour that is PLAIN, a trace over the table limit (not loaded), a missing owner (not loaded, no error of the writer); I1 to I3 and every read against a control store with pieces off (the rule of `tests/pointers.rs`); the model test with reopens in the cut seeds, and a floor of traces loaded.

**Planted bugs (when built).** POINTED not set from the recipes of other documents; POINTED set for a pointer inside one document (a needless rebuild, counted); GLUED not set (I3: a missing stitch); the hour of a piece taken from the write, not the document; a dead document loaded; `by_id` to a number whose document is gone; a whole text in an hour ignored (the hour shares again); the limits not checked; the facts loaded with no piece part (row 2 again).

**Stop rule.** On the second import of `small`: more than 5% of the trace hours end PLAIN, or (timed, quiet machine) the import more than 1.5 times as long as without the load: stop, and design the load off the writer thread (a prefetch of the traces of a batch on the caller's thread) on paper first.

### Gate 4. The fast search (after the reader contract of 6.7)

- **Built**: the reader state and its budget (6.7, points 1 to 4 and 8). `Word`, `PiecePhrase` (A, B, C, D), `Within`. The text condition last.
- **Smaller than in version 5**: C is today's phrase query on two more fields of the same segment. No stitch is looked for in another segment, no pair is read from a slot and a recipe.
- **Tests**: check 3 of 12.1 on every seed: the fast and the scan search on the same store and the same queries. `two_searches_under_one_budget`, `a_source_segment_over_the_budget`, `compressed_dictionary_reservation_counts_live_capacity`, a query that falls back after it filled cells, a lease over a commit that replaces the searcher. `parallel_segment_fallback_releases_query_leases` with the fast search. Stores with: pointer texts with an empty W (a long phrase must still test them: the bench's short cut "this segment has no word in W" is not taken over), dead owners, merges that change the order, a filter that picks few spans next to the text.
- **Planted bugs**: the bugs of step 1e (`results/pieces-planted-bugs-step1e.jsonl`) where their rule is in the store's code. New: a dead document is given as an answer; the state of a merged segment says "in order" when it is not; the largest end of a run is taken from the column header; the bits of a new segment are not made; C is asked for a phrase of 10 positions; `Within` has letters before a `prefix`; two words at one position are joined into one requirement; a piece number is cut to 32 bits; a part that does not fit is dropped with no scan; Y is scanned in place of X; a part that the cache dropped is no longer counted while a query holds it; the words list reserves the bytes of the word list on disk; a query waits while it holds cells.
- **Measured (timed)**: the kinds of F57 and F59 on a store, with segments in time order; each kind inside an AND with a trace id and with a time range of one hour; a count on the search threads; the first phrase after a merge on the 10 M store; the segments not in order after the live scenario; how often a query falls to the scan.
- **Stop rule**: a kind more than 3 times today on real data: the option stays off where search matters, and a FINDINGS section says why. A phrase with a trace id more than 3 times today: design the search that tests the spans the filter gives, on paper first.
- **Built (2026-12-03, F70, D180 to D187). Counted, not timed (rough clocks of a busy machine only).** `fast.rs`: `Word` (with the rule "the two lists cover the segment: every span"), `Within` (the words that only W has, sorted), the phrase A, B, C, D, the reader state with its budget (64 MiB, reserved before allocation, counted until the last holder lets go, 16 MiB a search, no room: the target is scanned, nothing waits). The text condition goes last (D181). Tests: check 3 of 12.1 in every case of the model test (the fast search, then the scan, against the reference; the generator makes phrases of 9 positions and of 10 to 24 over one and two cuts; floors on the counts of the fast search), `tests/fast.rs` (18: the tests of this list, and the cases the planted bugs asked for). Planted bugs: the list of this gate and the bugs of step 1e whose rule is in the store, in `results/planted-bugs-anu72-step3.jsonl` ("gate 4"). **What differs from the design**: no state "in order": D finds owners in the map of the trace hour (D182); A comes from the same match pass as the cells of B (D185); D tests by an index of the anchor per trace hour and first keeps only the spans whose stitches hold a window of the phrase around a seam (D186: a necessary condition, from the same reasoning as C); the count of a word by the sum of its lists is not built (a text query is a union of its input and output search, which Tantivy counts itself). Measured on the seven data sets with pieces on: every answer the answer of pieces off (1,022 queries), no segment fell back to the scan. **The stop rule is hit** (D187), by rough clocks of a busy machine: a phrase next to a trace id up to 13 times pieces off (the fast search makes the whole answer of a segment, and a filter that leaves few spans saves it nothing), and a long phrase on the full history up to 4.9 times. The search that tests only the spans the filter gives is designed on paper first.

#### Gate 4b. The search inside a filter, and the fixed cost of a query (PROPOSED, on paper; D188 to D194; version 3, after the review and the re-check of 2026-12-03)

**Built (2026-12-03, F77):** points 1 to 5 and the proof of point 9 (T1 to T21 but T19, N1 to N29); point 6 is not built. Every answer is right; THE STOP RULE IS HIT: on `small` a phrase next to a trace id takes 4.70 times pieces off even with a fuel that pays every step, because each call opens and pays the columns of the pieces of every segment (F77: the plan, `COLS` and a tighter charge of an open, on paper first).

**Why** (F70, D187, rough clocks of a busy machine). The fast search makes the whole answer of a segment for each part of a text condition: the match pass of each segment and field (A and the cells of B), the list `r_piece` of every matched run, the candidates of D. A trace id next to the text leaves a few spans, and saves none of that work: a phrase next to a trace id took 3.2 to 13.0 times pieces off (about 1 ms against 0.1 ms). And a small query pays a fixed cost of about 0.3 ms (a long phrase inside a piece on `real-wildchat` and `real-swe-smith`: 0.45 ms against 0.13 to 0.15 ms). Targets of the main session: a phrase next to a trace id at most 1.5 times pieces off, every kind of the gate at most 3 times, on real data, timed on a quiet machine (the kinds: point 8).

**The review of version 1** (Codex Astra, 2026-12-03: a read-only review of the design at `58396b1`, the code of gate 4 and `main` at `1cd0e09`; "build it after changes": four changes P1, two P2; the report is not in the repo). Version 1 had a probe of the other conditions up to `T + 1` documents, a work limit of "about two times the whole answer", the 16 MiB of a search taken as given, and no list of the shapes it covers. Where each change is answered:

| # | The review asked | Answer in version 2 |
|---|---|---|
| 1 (P1) | The direct path must fail or fall back exactly where today's path does: the limit of the expansions of a pattern is checked on the ORIGINAL segment before the scan of one candidate | The direct path tests one word and a phrase only. A level with `contains`, `prefix` or `errorText` takes today's path on every segment, so the scan keeps its check on the original segment. Gate 5 gets the rule of equal errors (point 2, "Why the errors are today's errors"; test T9, planted bug N10) |
| 2 (P1) | "Read up to `T + 1` live documents" is no cheap bound: a scorer can work long before its first document, deleted documents add visits, a range on a column with no terms may walk the whole column, a nested text may build a whole answer | NO PROBE. The choice is the smallest `doc_freq` of the KEY terms of the level: one look in the word list per key and segment, before any scorer is made. It is an upper bound of the candidates; when it is wrong the segment takes today's path at today's cost. A time range is never a source of candidates (point 3) |
| 3 (P1) | The work limit does not prove "about two times the whole answer": its units do not compare, and the fallback is the path that already missed the target | The relative bound is WITHDRAWN. An additive FUEL for the whole call, charged before each unit of work, a preflight for each unit that cannot stop; when it is gone, the segment and every later segment take today's path. Worst case: the time of gate 4 plus the fuel plus the looks. Three outcomes kept apart: no room, no fuel, an error (point 4) |
| 4 (P1) | The 16 MiB of "a search" is the counter of one `Part`, not of the request; temporary allocations are not reserved | One `Ask` for each public call: one 16 MiB count for every level, part, field and worker of the call and for their fallbacks. Every temporary allocation of the direct path is reserved before it is made; the exceptions are named (point 5). This fixes gate 4 too |
| 5 (P2) | A span filter is not a trace query: `findTraces` with a summary `traceId` and an `anySpan` text never meets a level with both | Point 1: 4b covers flat span filters only, and lists the shapes that keep today's path. Pushing a trace id into the span joins is 4d (on paper, not in 4b; named 4c before 2026-12-03) |
| 6 (P2) | An explicit scope of acceptance and a matrix of proof; direct tests that cannot hide behind a fallback | Point 8 (the kinds of 4b, and the kinds left to gates 5 and 6 by name), point 9 (each promise with its tests and planted bugs), the test policy `Direct` with no fallback (point 3), the measure of point 10 |

**The re-check of version 2** (Codex Astra, 2026-12-03, read only, at `9f9195c`: "build it after changes"; checked clean: the rule of the keys, the copies of a span, the commit that a search reads, the errors of patterns, the split of summaries and spans, the owner of the budget). Two P1 changes, answered in version 3:

| # | The re-check asked | Answer in version 3 |
|---|---|---|
| 1 (P1) | The fuel did not bound the work: one check or one seek was one unit, but a seek of Tantivy walks a skip list, a `RangeQuery` scorer scans its column when it is made, an exclusion walks when it is made, and the fallback does the work again | Point 4: the fuel counts STEPS of named PRIMITIVES, each charged before it runs by data known before (the length of a list, the blocks of its positions, the count of a column's values), with the source line of its work. The direct path makes no Tantivy scorer of a condition (a key is a cursor on its list, the range a value of the column), and a level with `and`, `or` or `not` keeps today's path (point 1). The worst case is stated exactly; the work that the fallback does again was charged when the direct path did it. Test T21 replays the work of every primitive and fails on a charge that is too small; the build writes it first (point 11) |
| 2 (P1) | A recipe is stored in packed runs (up to 256 pieces in a value), but `holds` reads one number for each piece: a reservation by the count of values can be 256 times too small | Point 2, "The recipe stays in runs": never expanded; `holds` walks runs; the reservation and the charge are the count of packed values. The same in gate 4's `long` and B. T15 has two recipes with the same count of values and very different lengths |

**The smaller path of the review, taken.** The review proposed one source of candidates: the short list of a term that every answer must have (the trace id first), with its `doc_freq` as the bound, the physical documents, and one matcher with positions, with the fuel and the budget shared. Version 2 takes it, for every term condition of a level (a trace id, a session, a user and the other terms are the same code). Its other idea, to read the trace with the public `get_trace` and test its texts, is not taken: `get_trace` builds every stored span and the whole text of each, a history too (`query.rs` `get_trace`), so it has no bound in a small number of spans and no rule of room. It stays an idea for a reference only.

**1. The scope: which queries 4b changes.**

| Shape | In 4b |
|---|---|
| A level of a SPAN filter (`search`, `count`, `aggregate`, and every other caller of `Store::build` on the spans searcher) whose own AND has a text part (`text` as `Words` or `Phrase`) and a KEY: a positive term condition of the same level (`traceId`, `sessionId`, `userId`, `name`, `kind`, `model`, `service`, `environment`, `tag`, an attribute, `hasError`, `rootOnly`); and NO other condition but more keys and a time range: no `and` child, no `or`, no `not`, no `errorText` (a FLAT level; `rootOnly` is a key only when it is true, `hasError` with its value) | YES: the direct path when the shortest key is short (point 3) |
| The same with a time range (`from`, `to`) of the level | YES: the range is checked on each candidate (point 2, step 3), never a source |
| A time range alone next to a text (the hour kind of F70: 0.85 to 2.44 times) | No: today's path |
| A level with an `and` child, an `or` or a `not`, with or without a text in them; a key in a parent level with the text in a child; a term in an `or` branch or under `not` (no key: it does not hold for every answer) | No: today's path. Their scorers have no bound on their work at one document (an exclusion walks when it is made: the re-check), so version 3 does not ask them at a candidate. Each `and` child is a level of its own: a flat child with its own key and text is narrowed by itself. A later version may ask such trees at a candidate with the primitives of point 4 |
| `contains` and `prefix` (one word or several); `errorText` | No: today's path (point 2) |
| A trace query (`find_traces`): a summary filter (`traceId`, `userId`, `sessionId`, a time of the trace) with `anySpan` or `root` text | No: today's path. But a span condition of a join that has its OWN key and text (`anySpan: [{traceId, text}]`) is a span filter (`plan_spans` calls `build`): row 1 narrows it. A summary condition is never copied to the spans in 4b (4d below) |
| `find_sessions`, `get_session`, scores, saved sums, rollup rows | No text, or not the spans index: nothing changes. A segment of the traces index has no recipe, so step 1 of point 2 takes today's path |
| A query with no searcher (a delete by filter) | No: today's path (no fast search, D180) |
| A store with no pieces | No: nothing is made (step 1 of point 2) |

**4d, on paper only (D194; not built in 4b, not in its acceptance; named 4c before 2026-12-03, when gate 4c became the fix of a long key list, D300).** The trace id of a trace filter pushed into its span joins. When the own list of a trace filter (not under `or` or `not`) has `traceId = t`, each `anySpan` and `root` condition that is planned as a join (`Plan::Spans`, `Plan::Root`) and has no `traceId` of its own gets `traceId = t` at its own level; row 1 then narrows it. Why no answer changes: `resolve` intersects every join with the summaries of `tr_id = t`; the join with `t` drops only spans of other traces, whose traces the intersection drops anyway; `root_join` decides each trace alone and keeps every matching span of `t`. A summary `userId`, `sessionId` or time is NEVER copied to the spans: a span may have another user or none, and the start of a trace is not the start of each span; a later design first resolves the summaries to trace ids and limits the span join to them. `anySpan` conditions stay separate witnesses; a trace `not` keeps its universe of summaries. Its tests when it is built: each join with and without the push on traces with spans of another user and session; each kind of root of `root_join`; a `not` and an `or` of trace filters; two `anySpan` witnesses.

**2. The direct path of a segment** (version 3: every step is a PRIMITIVE of point 4, charged before it runs; no scorer of a condition is made). `Store::build` puts the text conditions last in the AND of a level (D181). An eligible level (point 1) is one query `Narrow { keys, range, parts, whole }`: `keys` its term conditions, each the SAME `Term` as the `TermQuery` of `whole` (the field, the JSON path, the type, the normal form of a number); `range` its time range, if it has one (`from <= started_at < to`); `parts` its text parts (for each: the `fast::Part`, today's query of each field, the `Scan` of each field); `whole` the query of today (`all_of(must, not)` with the texts last: gate 4 as built, with the `Ask` of point 5; points 4 and 5 call it `whole'`). For each segment its weight does:

1. No part has a recipe in either text field in this segment (`ScanWeight::recipes`): `whole`. Every segment of a store with no pieces, and of the traces index.
2. The choice (point 3): `whole`, or the steps below.
3. THE CANDIDATES. A WALK of the shortest key's list, in the order of the documents; a deleted document is skipped (the alive bits). Each other key: a cursor on its list (one OPEN), then a SEEK to each candidate (the targets increase, so the cursor only goes forward). The range: the VALUE of `started_at` of the candidate (every span has one), compared with the half-open bounds. No Tantivy scorer of a condition is made: a `RangeQuery` scorer scans the column when it is made (`RangeDocSet::new` calls `fetch_block`, unless the range is outside the column's minimum and maximum), and an exclusion advances when it is made.
4. THE TEST of each candidate `d`, part by part (a part holds when its input or its output holds; the answer of the segment is the candidates for which every part holds). For one field of `d`:
   - No pointer in the field (no recipe, or a recipe that is its own run, D150): one word: a SEEK in its own list. A phrase: a SEEK in each word's list, the POSITIONS of each word in `d`, then a MATCH: today's rule, each word at its offset, two words at one offset two requirements (the matcher of the cells, `matches_in`, on one document).
   - A pointer in the field: one word: a SEEK in its own list OR in its W list (I2). A phrase: the RECIPE of `d` (in runs: the paragraph below), then `holds` for EVERY match: inside a piece, over a glued pair, over a seam, over three pieces or more (`holds` walks left and right through the real recipe for each offset of the phrase; no limit of two pieces). NOT the path `long` of D: its candidates by words and its filter by the stitches assume that A and B already found the matches inside a piece, and the direct path has no A and no B. `holds` needs the MAP of the trace hour (the owners: a WALK of the trace's list in EVERY segment of the held searcher, both text fields, live documents only, the VALUES of `p` and `o`, a SORT) and the ANCHOR index (the POSITIONS of the anchor word in each owner, a SORT): each once for a trace hour in a call. The keys and the range never filter the owners (an owner may have another name, kind or user than `d`). A piece is placed with its stored gap (`piece_at`); no gap is added between two pieces of the recipe, and nothing is cut again into words. A number with no live owner is the error of damage (`piece_of`), as the scan's resolver reports it: an error of the query, not a fallback.
   - Each physical document is tested alone: two live copies of one span id are two candidates (no look by span id, no `get_span`). The order of a list and its cursor stay with today's collectors: `Narrow` is a scorer of documents.
5. The answer of the segment is the sorted list of its answers (at most `k` numbers, reserved), given by a scorer over that list: the direct path makes no bit set of `max_doc` (its setting to zero is work that grows with the segment). When the direct path stops (no fuel, point 4; no room, point 5) it drops everything it made for the segment, its leases first, and `whole` answers the segment. No answer is ever made of parts of both paths.

**The recipe stays in runs** (the re-check, 2). A recipe is stored as packed values (`r_in`, `r_out`: `first << 8 | count - 1`, at most 256 pieces a value, `cut::runs`, `cut::run_of`). Gate 4 expands it, with no reservation, into one number for each piece (`recipe.extend(r.values_for_doc(d).flat_map(cut::run_of))` in `long` and in B): one value of 256 pieces becomes 256 numbers, so a reservation by the count of values can be 256 times too small. Version 3 never expands a recipe:
- The read: the count `R` of the candidate's values comes from the offsets of the multi-valued column, BEFORE the values; `R × 8` bytes are reserved and `128 + R` steps charged (VALUES), then the packed values are read into one list. With no room or no fuel, nothing is read.
- A place in the recipe is (run `r`, index `j` in the run); its number is `first(r) + j` (checked arithmetic; a first number is below 2^56, a count at most 256). The next place is `(r, j + 1)`, or `(r + 1, 0)` at the end of a run; the place before is `(r, j - 1)`, or `(r - 1, count(r - 1) - 1)`.
- The anchor index of a trace hour is a sorted list of (piece number, where its places start, how many) over one flat list of places, both reserved before they are filled (by the owners' `term_freq`). For a run `[f, f + c)`, `holds` searches the first entry at or after `f` (a binary search) and takes the entries below `f + c`: each is a hit at `(r, number - f)`. The work grows with the count of runs and of hits, not with the count of pieces.
- The same in gate 4: `long` and B's check that a recipe names `lo ..= hi` read runs too (B: the run that holds `lo`, then the numbers up to `hi` over the runs after it). The scan's resolver (`owners.rs`) still builds whole texts: its budget is D157 (gate 6), not this gate.

**Why the errors are today's errors** (review 1). Today's query of one word (`TermQuery`) and of a phrase (`PhraseQuery`) on a text field has no error that depends on the data: the limits of a phrase (its positions, the guard of the gap) are checked in `Store::build`, before either path. The only error of today's text queries that depends on the data is the limit of the expansions of a pattern (`RegexPhraseQuery`, 16,384 words, checked per segment and pattern in order, a pattern with no word ending it early: `regex_phrase_weight.rs`), and `contains` and `prefix` never take the direct path. `errorText` is a query of `error` alone (never cut, never a `Part`, never "input OR output"); a level that has it is not eligible. The direct path makes no scorer: a key is a list of the original segment (a word that is not there: `k = 0`, no answer, as in `whole`), the range a value of a column; neither has an error that depends on the data. On a damaged store (a number with no live owner: I1 broken), the direct path gives the error of the scan, the reference; `whole` may not read that piece and may answer. Gate 5 brings `contains` and `prefix` with the rule "the same answers AND the same errors": the check of the expansions on the original segment, for each field that the original query asks, patterns in order, repeated patterns summed, an empty pattern ending it early, before any test of one candidate.

**3. The choice, with no probe** (review 2). For an eligible level and a segment: `k` = the smallest `doc_freq` of its keys in the segment (`TermInfo::doc_freq`, from the word list of the segment; a key that is not in the word list: `k = 0`, and the level has no answer in the segment, as in `whole`). `k <= T`: the direct path. Else `whole`. Before the choice nothing is read but one LOOK in the word list for each key (the look that the `TermQuery` of `whole` makes too; a level has a few keys). The looks are paid from the fuel (point 4); with no fuel left, a segment takes `whole` with no look.

- `doc_freq` counts deleted documents too, so `k` is an upper bound of the live candidates: the direct path never has more than `T` candidates. This holds only because a key is a MANDATORY positive condition of the level (point 1): a term in an `or` or under `not` bounds nothing and is never a key.
- When the estimate is wrong: (a) `k > T` but few live candidates (many deleted, or the other keys or the range take few): `whole`, the cost of today, nothing spent on the choice but the looks; (b) `k <= T` but the candidates are costly (long histories, many trace hours of a session or a user): the fuel stops the direct path (point 4). There is no third way.
- `T` is 1,024 to start (`fast::NARROW`); the timed run sets it (where the two paths cross, on the seven data sets, a trace id, a session and a user). Tests set a POLICY, not a number: `testing::narrow(&store, Adaptive | Direct | Whole)`. `Direct` takes the direct path on every eligible segment, whatever `k`, and turns the fallback OFF: a direct path that stops is a test failure, so a wrong direct test cannot hide behind a right `whole`. No `T + 1` is ever computed.
- A time range is NOT a source of candidates: a range on a column (on schema 12 `started_at` has no terms) gives no cheap count of its documents in a segment, and a walk of the column to count them can cost more than the whole answer (`RangeDocSet::fetch_block` reads document ranges until it finds a match or the end). The hour kind of F70 is within 3 times on today's path.

**4. The fuel: steps of named primitives** (review 3; re-check 1). Version 1's work limit ("about two times the whole answer") is withdrawn, and so are version 2's units (one unit for a check or a seek): a seek of Tantivy walks a skip list, and one check by a scorer could walk a column. Version 3 counts STEPS. A step is one of: a value decoded, visited, compared or moved (a document, a frequency, a position, a value of a column, an entry of a map or an index); a skip entry read (at most 12 bytes, `skip.rs`); a byte of bit widths summed (`positions/reader.rs`, `advance_num_blocks`); a byte of a word followed in the word list. Each step has a known maximum of work; how long a step takes is measured, not promised. The direct path does its work ONLY through the primitives below, and each primitive is charged BEFORE it runs, by data known before it runs.

| Primitive | Its work in Tantivy 0.27 (the source) | Steps charged, before it runs |
|---|---|---|
| LOOK: a word's term info in a segment's word list | the FST of the word list, for the bytes of the word; one term info (`TermInfoStore`) | the bytes of the word + 64 |
| WALK the shortest key's list (the candidates) | the decode of each block of 128 documents and frequencies; each document visited, with its alive bit | `⌈k / 128⌉ × 256 + 2k` (`k`: its `doc_freq`, from the LOOK) |
| OPEN a cursor on a list (`read_postings_from_terminfo`) | the open decodes the first block (`block_segment_postings.rs`, `open`); while the targets go forward, the skip list is read at most once, entry by entry (`skip.rs`, `seek`) | `256 + ⌈df / 128⌉`: ALL the skip entries of the cursor's life, at the open. A target before the cursor's document opens a new cursor (a new LOOK and OPEN) |
| OPEN with positions | the same, and the head of the term's positions (`PositionReader::open`); while the offsets go forward, each bit width is summed at most once (`advance_num_blocks`) | the OPEN + `1 + B` (`B`: the bitpacked blocks of the term's positions, below) |
| SEEK a cursor forward to `d` | the skip entries (paid at the OPEN), the decode of the block of `d` (128 documents, 128 frequencies), a search in the block (`segment_postings.rs`, `seek`) | 384 (a W list, which has no frequencies: 256) |
| POSITIONS of the cursor's document | the sum of the frequencies before it in its block, the decode of each block of 128 positions it touches, the copy (`append_positions_with_offset`, `PositionReader::read`) | `128 + (⌈tf / 128⌉ + 1) × 128 + tf` (`tf`: `term_freq`, known after the SEEK) |
| VALUE of a column at `d` (`started_at`, the ordinal of `trace_id`) | a block and a bit unpack; the rank in the index of an optional column | 64 (the rank of each kind of block of an optional index: to check at build, T21) |
| VALUES of a multi-valued column at `d` (`r`, `p`, `o`) | two offsets, then `n` values | `128 + n` (`n` from the two offsets, read before the values) |
| TEXT of a column ordinal (the trace id of a candidate when the key is not the trace id; kept for the call by segment and ordinal) | the block of the ordinal found by a binary search of the index (`BlockAddrStore`: the store blocks, then at most 128 addresses), decompressed, then decoded up to the ordinal (`dictionary.rs`, `ord_to_term`) | `64 + 8 × (bits(blocks) + 8) + 3 × C` (`C`: the largest block of the dictionary once decompressed, from BLOCKS; after the review of 2026-12-03, D199: before it was `64 + 4,000 + the longest key`, under the work of a block of 4,000 bytes) |
| BLOCKS: the headers of the blocks of a dictionary (once for a call and segment, before the first TEXT) | for each block a u32 length, a mode byte and, for a zstd block, its frame header with the content size (`block_reader.rs`, `read_block`; no entry is read) | `64 + 24 × ⌈bytes / 6⌉` (a block is at least 6 bytes, its header at most 23 bytes read); replaces KEYS (a walk of every entry charged by the compressed bytes: 1,873 steps for 20,001 entries, D199) |
| DIRECTORY: a column found by its name in the columnar's directory (`dynamic_column_handles`) | the blocks of the directory's sstable that hold the name (at most two), decompressed and decoded | `64 + 4 × (4,000 + 64 + 2 × the bytes of the name)` |
| OFFSETS: the two offsets of a multi-valued column at a document (`value_row_ids`) | the rank in its optional index and two start offsets | `2 × 64`, paid before the read; VALUES then pays the values (and the offsets again: `values_for_doc` reads them again) |
| HEAD: the head of a term's positions range (the VInt of `B`) | a VInt of at most 10 bytes of the mapped file | 16, paid before the read, also when the positions file is kept |
| MATCH a phrase in one document | for each place of the requirement with the fewest places, a binary search in each other requirement's places | `p_min × (requirements - 1) × (⌈log2(p_max + 1)⌉ + 1)` (the counts of places are known after the POSITIONS) |
| SORT `n` entries (the map of a trace hour, the anchor index) | a sort | `n × (⌈log2(n + 1)⌉ + 1)` |
| GROW a list or a map to a new capacity | a move of every entry | the new capacity |
| HOLDS: one run of the recipe | a binary search in the anchor index of `A` entries | `⌈log2(A + 1)⌉ + 1`, and 1 for each hit |
| HOLDS: one step of the walk to a neighbour piece | a binary search for the owner of a number in the map of `n` runs, then the ends of its own pieces | `⌈log2(n + 1)⌉ + 1`, then the VALUES of `o` |
| COLUMN OPEN on a miss of `COLS` (point 6; with no `COLS`, the columns of the call) | the blockwise-linear codec reads a header of at least 3 bytes for each block of 512 values (two VInts and a bit width: `blockwise_linear.rs`, `load`; `line.rs`) | the bytes of the column on disk / 3, + 64 (`DynamicColumnHandle::num_bytes`, known before the open); the index of an optional or a multi-valued column by the same rule, to check at build (T21) |

`B`, the blocks of a term's positions: the head of its positions range is a VInt of `B` (`PositionReader::open`). By the source, 0.27 has a public way to read it (`Segment::open_read(SegmentComponent::Positions)`, `CompositeFile::open`, the field's slice; the footer of the composite file once for a segment and a call, one step for each field of the schema): to check at build. If that way fails, `B <= positions_range.len()` (every block has one byte of bit width) is safe, but about 100 times high for a common word, and a phrase with a common word would then mostly take `whole`.

The direct path is bounded only if it does NO other work: no loop, sort, map or column outside the table (new work gets a row first), and no Tantivy scorer (point 2). The bounds hold on a directory that maps its files (a local store: `dir.rs` reads through `MmapDirectory`). A directory that copies a list when it opens it (S3, a cold read) does more, which is not in this bound (not measured; gate 6).

THE FUEL. One count of `F` steps for the whole public call (in its `Ask`, point 5; `fast::FUEL`, `testing::narrow_fuel`); the LOOKs of point 3 are paid from it too. Before a primitive, a worker takes `max(64, the charge)` from the shared count, and it spends only what it took: the steps spent are never more than `F`. (A worker can stop with up to 63 steps that it took and did not use while another worker still works: that is no work over `F`.) When the fuel cannot pay a primitive, the primitive does not start: the segment's direct work is dropped (point 2, step 5) and `whole'` answers the segment; every later segment of the call takes `whole'` with no try and no look.

THE WORST CASE of a call, exactly: (1) the work of `whole'` on each segment that took it or fell back to it, where `whole'` is the whole path WITH the `Ask` of D191 (not gate 4 as built: on a query of several parts it can scan sooner, because its 16 MiB are now for the call; point 5 keeps the direct work out of that room); plus (2) at most `F` steps of direct work in all, the looks, the work dropped at each stop and the column opens included; plus (3) a fixed bookkeeping for each segment and each reservation. The fallback DOES repeat work of the direct path (the looks, the cursors, the positions, the recipe): that work was charged in (2) when the direct path did it, and `whole'` does it again as its own work in (1). There is nothing else. Steps are not time: `F` is set by the timed run, and the time of a call that stopped is measured apart (point 10).

Three outcomes, apart in the code and in the counts: NO ROOM (point 5) and NO FUEL fall back to `whole'`; an ERROR (of reading, of damage) is the error of the query, never a fallback.

**5. Memory: one owner for a call, with two counts** (review 4; version 3). Today the 16 MiB of a search is the counter of one `Part` (`FastWeight::search_lease` charges `Part.cells.bytes`), and `Store::build` makes one `Part` for each text part (each word of `Words` is a part), so a query of several parts can hold several times 16 MiB of the 64 MiB of the store; the 64 MiB still bound the total of the charged reader state. 4b makes ONE `Ask` for each public call: the call makes it and gives it to every `Store::build` it runs (each level, each part, both fields, every worker of the segments, each join of a trace query). The `Ask` holds the fuel and two counts of bytes, both inside the 64 MiB of the store:
- `search` (16 MiB, `SEARCH_BUDGET`): the cells of B and the work of D, for every part of the call: the room of `whole'`. Gate 4 then keeps its own promise of 6.7 point 3 (test T14).
- `direct` (`DIRECT_BUDGET`, 4 MiB to start, set by the measure): the work of the direct path. It is apart from `search`, so the direct work of one worker never takes the room that `whole'` of another worker of the same call needs: `whole'` has the room that it has with no direct path. The 64 MiB of the store stay shared: while direct work lives, it is room of the store that another search, or a `whole'` that needs the last room of the store, cannot use (named here; measured with 4 calls at once, point 10).

Reserved BEFORE it is made, in its count and in the store, for CAPACITIES (a list that grows reserves its new capacity before the push that grows it, and the GROW is charged to the fuel): the candidates and the answers (`k` numbers each); each cursor (`CURSOR_BYTES`, as in gate 4); the packed runs of a recipe (`R × 8`); the map of a trace hour (each entry before its insert); the anchor index (its entries and its flat list of places, by the owners' `term_freq`); the positions of a word in a document (`tf × 4`); the starts of the matcher (`p_min × 4`); the memo of the places of a word in an owner. The anchor places are borrowed, never copied (gate 4's `long` copies them today, `places.clone()`, which goes).
- The direct path drops its leases BEFORE `whole'` starts, and so before any wait for the scan lock.
- NOT counted, and named so: the scorers, blocks of lists and readers of columns of Tantivy that `whole'` makes; the footer of the composite file of positions (Tantivy's: a few bytes for each field); the bit set of the answer of a segment of `whole'` (`max_doc / 8` bytes, as today); the small index of the scan (D157, gate 6); the columns of `COLS` (counted by their own reservation, point 6). The 64 MiB is the bound of the counted parts of the reader state, NOT of the process. The memory of several calls at once is measured apart (point 10).
- No room in its count or in the store: `whole'` (with its own rules of room, which may scan).

**6. The fixed cost of a query: what is made for each query, and what is kept.** Read in the code of gate 4 (`fast.rs`, `scan.rs`), not yet profiled: the profile comes first (the tools of D173, `SEARCH_LOOP` of `tests/real_search.rs`, a long phrase inside a piece on `real-wildchat` and `real-swe-smith`), then only the items it shows.

| Made for each query | Where | Kept where, and under which rule |
|---|---|---|
| The columns of the pieces of each segment (8: `p`, `o`, `r` of both fields, `started_at`, `trace_id`) | `FastWeight::cols`; `ScanWeight::recipes` opens `r` again for each part and field | Only if the profile shows the opens: a part of the reader state (`COLS`), kept by segment id as `SegInfo` is. Its reservation must be known BEFORE the open, because the open allocates: the blockwise-linear codec reads a header for each block of 512 values and allocates one `Block` for each (rounded up), and an optional or a multi-valued column allocates its index too (Tantivy columnar 0.27). Proposed: an upper bound from the bytes of the column on disk, known before the open (each `Block` in memory comes from a header of at least 3 bytes on disk, so blocks are at most the bytes / 3: point 4, COLUMN OPEN), checked in the pinned source for each codec and against a COUNTING ALLOCATOR in a test (a `#[global_allocator]` that counts the bytes of a scope): cold, and four cold misses at once. Without that check `COLS` is not built: the same estimate in the reservation and in `state_parts` proves nothing. `recipes` looks for the part WITHOUT making it (a store with no pieces never makes it) |
| The term infos of the words of a phrase in a text field: the cell looks them up (`matches_in`), D again with those of W | `matches_in`, `long` | Within one query, by (segment, field, word): D takes those of the cell of ITS segment and field and looks up W only. Never across segments or fields |
| The pattern of `contains` and `prefix`: compiled for today's `RegexQuery` and again for `Within` | `Store::build`, `FastWeight::new` | One `Regex` (`RegexQuery::from_regex`) shared only by queries of the SAME pattern: a `contains` and a `prefix` of one word are two patterns |
| The prune of the cache (a walk of the cache and a list of the segment ids) | `FastWeight::new`, for each part and field | Once for a generation of searchers (`Searcher::generation().generation_id()`), WITH RETIREMENT: a prune keeps the part of a gone segment that a search holds (its count stays until its last holder drops it, D183) and sets a mark "retired parts held"; while the mark is set every query prunes again, whatever the generation; the mark goes when no retired part is left. Without the mark: a query holds part A; a new generation prunes and keeps A; the query ends; every later query sees the same generation and skips the prune, and A stays counted for ever |
| The match pass of each segment and field (A, the cells of B) | `cell` | NOT kept: it depends on the phrase. It is the work of today's `PhraseQuery`. Cells stay local to the query |

Nothing new is made for a store with no pieces: `Narrow` stops at step 1 of point 2, and point 6 is reached only where the fast search is.

**7. Answers identical.** Each test of a candidate is today's rule on its whole text: one word by I2; a phrase by `holds`, which is complete (every match has its anchor word in some piece of the recipe, and every other word is looked for at its place) and sound (positions of real words of the owners, the same bytes for ever: 1.5); a text with no pointer by its own lists, as `PhraseQuery`. The scan stays the reference: the model test asks every text query four ways (point 9). The direct path reads the `not` of the level as `whole` does: a candidate is a document that every other condition of the level takes. An inherited limit, D171: under a collision of identities over two batches (2^-128, or a test hook) W and the stitches follow the first text, so I2 and I3 may not hold there; the direct path reads W only for one word and never reads a stitch. That limit is not new and not a blocker for a normal client.

**8. What gate 4b must reach: the scope of acceptance** (review 6). On the code merged with `main` (schema 12), timed by the main session on a quiet machine, pieces on against off, back to back, on the seven data sets:

| Kind | Target, for each of the count, the list, the count on 4 threads |
|---|---|
| A phrase of 2 to 6 words and of 10 to 20 words over a cut, with the trace id of its span | at most 1.5 times pieces off |
| One word, with the trace id of its span | at most 3 times |
| The three kinds above with the session id of the span, and with its user id | at most 3 times |
| The kinds of F70 with no filter (but the two named below) and the hour kind | at most 3 times |
| Any answer or any error that differs from pieces off or the scan | FAIL |

NOT in the acceptance of 4b, by name, each with its place: `contains` of several words (gate 5; today 17 to 2,435 times: the scan); a long phrase over a cut on the full history (4.9 on the list, 2.9 on the count: its profile is step 1 of point 11, its remedy is designed on paper from that profile before gate 5 is built); trace queries with a summary filter (4d); the stricter target of gate 6 for the default (one word). Gate 4b does not make pieces the default.

**9. The proof: what each promise has.**

| Promise | Tests | Planted bugs |
|---|---|---|
| P1. The direct path gives today's answer: one word and a phrase, with and without a pointer, inside a piece, over a seam, over three pieces, escape variants, a recipe read in runs, every eligible shape | T1, T3, T4, T5, T12, T15 | N1, N5, N6, N7, N16, N21, N22, N28 |
| P2. It gives today's errors, and the error of the scan on a damaged store | T6, T9, T10 | N10 |
| P3. The scope: keys only from the level's own AND; a flat level only; the spans index only; the shapes of point 1 that keep today's path keep it | T8, T17, T18 | N3, N9 |
| P4. The choice: `k` of this segment, an upper bound, deleted documents never answers | T2, T11 | N2, N8 |
| P5. The fuel: every primitive charged before it runs, at least its work; no direct work outside the primitives; one fuel for the call; the whole partial answer dropped; the three outcomes apart | T13, T21 | N4, N23, N24, N25, N26, N28, N29 |
| P6. Memory: one `Ask` for the call with two counts, temporaries reserved (capacities) before they are made, a recipe never expanded, leases dropped before the fallback | T14, T15, T16 | N12, N13, N17, N27 |
| P7. Copies of one span id and cursors | T7 | N11 |
| P8. A store with no pieces makes nothing | T17 | the control of `the_fast_search_answers_as_the_scan_and_the_control` |
| P9. The fixed cost (only the items built): kept parts counted and keyed right, retirement | T19 | N14, N15, N18, N19, N20 |
| P10. The targets | T20 and the timed run (point 10) | the stop rule |

The tests (each against the control with pieces off and the scan; each fails without its rule):
- T1. The model test asks every text query of every case FOUR ways: policy `Direct` (fallback off), policy `Whole`, policy `Adaptive`, and the scan (`SCAN_SEARCH`), each against the reference; each case also with a key: the trace id, the session and the user of a span of the case, and the trace id of ANOTHER trace than the text's. Floors on the new counts of `FAST_NAMES` for each kind of case (one word with and without a pointer; a phrase inside a piece, over a seam, over three pieces; an escape variant; no pointer): direct answers FOUND and direct candidates REJECTED, both above 0 (a positive and a negative for each kind).
- T2. `a_phrase_next_to_a_trace_id_tests_the_trace_only`: the counts: the candidates are the live documents of the trace in the segment; no cell of B and no candidate of D is made. With a miss, a near miss (one word changed), and a phrase of another trace.
- T3. `the_direct_test_of_a_phrase_with_pointers` (texts laid out by hand): a match inside a piece, over a seam, over three pieces; the anchor in the first and in the last piece; short and long phrases; near misses that must not match; a match in the output only.
- T4. `escape_variants_han_thai_and_long_words_in_the_direct_test`: two words at one position, Han and Thai text, a word too long to index inside the phrase, positions after a cut.
- T5. `owners_outside_the_candidates`: the key `name` that the owner does not have; an owner in another segment; an owner by the other text field; a dead copy and a live copy of an owner.
- T6. `a_number_with_no_live_owner_is_an_error` (laid out by hand): the scan and the direct path give the error of damage.
- T7. `two_copies_of_one_span_id_and_a_cursor`: two live copies with different texts, a page that ends between them, a merge and a refresh, the saved cursor continued; it compares the rows (texts and previews) and the order of the pages, not only the ids.
- T8. `the_scope_of_a_key`: a level with an `and` child, an `or` or a `not`, with and with no text in them: `whole` with no direct work (by the counts and `testing::fuel_log`); a term in an `or` branch and under `not`: no key; an empty `or`; a `not` in a `not`; a filter of `not` only; a key in a parent and the text in a flat child (the child is narrowed).
- T9. `contains_next_to_a_trace_id_keeps_the_word_limit` (the review's case): a segment with 9,000 words of the form `a<number>a` and a candidate picked by its trace id; `contains("a a")` is the error of the limit on every policy.
- T10. `error_text_is_never_a_part`: a level with `text` and `errorText`: `whole`; `errorText` answers from `error` alone.
- T11. `k_and_the_deleted_documents`: `k` = `T - 1`, `T`, `T + 1` (with `T` set by the hook), with deleted documents in the list: the choice by the counts, the answers the same.
- T12. `a_time_range_next_to_a_trace_id`: a range that drops some candidates, with spans exactly at `from` (taken) and at `to` (not taken); on schema 12 a column with no terms: the answers; the direct path ran (by the counts); no scorer of the range was made.
- T13. `the_fuel` (on the policy `Adaptive`: it needs the fallback): a small `F`: the direct path stops, `whole'` answers, nothing of the partial answer stays; a fuel enough for one segment: the next segment takes `whole'` with no try and no look; an error of damage is an error, not a fallback; the counts of the three outcomes apart. Then with `F` FIXED and more unrelated documents in each run (a rare key at a high document number; common words in the phrase; a range whose first match is late in the column; a level with a `not`, which takes `whole'` with no direct work): the charges grow with the lists, and the refusal comes BEFORE the primitive that it cannot pay (no cursor opened, no positions read, no recipe read: by `testing::fuel_log`); the answers stay the same.
- T14. `one_ask_for_a_call`: two parts, both fields, 4 threads, two levels: what is counted never passes the search budget of the call; each reservation covers its allocation; with a budget that is tight, a part falls back.
- T15. `the_temporaries_are_reserved` (the counting allocator): what the direct path allocates in the scope is at most what it reserved: a candidate with a long recipe and a word with many positions; TWO candidates whose recipes have the same count of packed values (4) and very different lengths (4 runs of 256 pieces, a full run, and 4 runs of one piece), with a budget that fits 4 values and not 1,024 numbers: both are tested, nothing is expanded; with a budget just too small, nothing is allocated and `whole'` answers; with a fuel that cannot pay the read of the recipe, it is not read. Gate 4's `long` with the same recipes under the allocator: its expansion is no longer there (it fails on the code of gate 4).
- T16. `the_leases_go_before_the_fallback`: after a stop, `state_used` holds only the parts of `whole`; a fallback that scans waits for the lock with no lease of the direct path.
- T17. `a_store_with_no_pieces_never_narrows`: its counts and its budget stay 0, no look of point 3 is made.
- T18. `the_joins_of_a_trace_query`: `anySpan: [{traceId, text}]` is narrowed; a summary `traceId` with an `anySpan` text is not; a query of the traces index makes no work of `Narrow`.
- T19. Only for the items of point 6 that are built: `the_columns_of_a_segment_are_kept_and_counted` (the counting allocator: cold, and four cold misses at once), `term_infos_by_segment_and_field`, `one_pattern_only_for_the_same_pattern`, `a_retired_part_is_swept_later` (the sequence of point 6).
- T20. `tests/real_search.rs`: the kinds of point 8, and the cases of point 10.
- T21. `every_primitive_is_charged_its_work` (WRITTEN FIRST: point 11). The test makes lists whose contents it knows (1 to 100,000 documents, term frequencies 1 to 1,000, so skip entries, blocks of documents, blocks of positions and short tails all occur), a multi-valued column of runs, and maps and indexes of known sizes. It drives each primitive with targets that go forward, that jump far, and that go back; each call is logged with its charge (`testing::fuel_log`). The test replays the log on the known contents with the work of the pinned source (skip entries passed, blocks decoded, bytes of bit widths summed, blocks of positions decoded, values read, compares of each binary search and sort, entries moved by a growth) and asserts that the charge of EVERY call is at least its work, and the sums too. It fails on a charge of one step for a SEEK (the rule of version 2): that is the first failure that the build sees.

The planted bugs (each in a scratch copy, seen to fail, put back; `results/planted-bugs-anu72-step3.jsonl`, step "gate 4b"). The semantic ones (N1 to N11, N16, N21, N22, N28) run with T1 on the policy `Direct`, so that a fallback to a right `whole` cannot hide them; the resource ones (N12, N13, N17, N23 to N27, N29) run with T13 (on `Adaptive`: it needs the fallback), T14, T15 and T21:
N1 the direct path tests the input only; N2 a deleted candidate is tested and taken (the alive bits not read); N3 a level with a `not` (or an `or`, an `and` child) let into the direct path; N4 the stop keeps the part of the answer made before it; N5 a field with no pointer is tested by W only; N6 a phrase of a field with a pointer is tested in its own text only; N7 the direct path of a phrase uses `long` (candidates by words, the filter of the stitches); N8 `k` from the word list of another segment; N9 a term in an `or` branch taken as a key (and one under `not`); N10 a `contains` part let into the direct path (the expansions of the original segment not checked); N11 the candidates made unique by span id; N12 the positions decoded before their reservation; N13 an `Ask` for each part (the budget of the call starts again for each part); N14 term infos kept by word only (those of another segment); N15 the prune skips while a retired part is held (no mark); N16 the owners of the map filtered by the keys of the level; N17 the leases of the direct path held while `whole` runs; N18 one pattern for a `contains` and a `prefix` of the same word; N19 the kept columns of another segment (kept by kind only); N20 the kept columns no longer counted while a search holds them; N21 a gap added between two pieces of a recipe; N22 two words at one offset joined into one requirement; N23 the fuel of each segment starts full (not the call's); N24 a SEEK charged one step (version 2); N25 an OPEN charged without its skip entries (`⌈df / 128⌉`); N26 the range asked by a `RangeQuery` scorer made at the start of the segment (its construction not charged); N27 the recipe expanded into piece numbers with a reservation by its count of packed values; N28 `holds` steps over every piece of a run while it is charged for each run; N29 the positions read before their charge (a refusal after the work). N18 to N20 only for the items built. Variants that must pass: the fuel with no end; the policy `Whole` on every case; the policy `Direct` on every case. And every planted bug of gate 4 again on the changed helpers (`matches_in`, `holds`, the owner map, `room_search`).

**10. The measure.** Counts (any machine): for each data set and kind, the segments of each path, the candidates, the fuel spent, the stops by outcome, the work dropped at a stop. Timed (the main session, a quiet machine, the merged build of schema 12, the same data and settings, pieces on against off, back to back): the kinds of point 8, and also: misses and near misses (a phrase that is not there; one word changed); a phrase of one trace with the trace id of another; the largest session and user of each set; large histories; a store with many deleted documents (an upsert of half of a set); `k` at `T - 1`, `T`, `T + 1`; a key with a narrow time range. For each query its ratio AND its time in ms (not only the sum of medians of a kind); the count, the list and the count on 4 threads apart; warm, then the first query after an open and after a merge, then 4 calls at once (with the memory of the process), apart.

**STOP RULE: a phrase next to a trace id more than 1.5 times pieces off, or a kind of point 8 more than 3 times, on real data; or one answer or error that differs: stop, and design on paper again.**

**11. Build order.** (0) The merge with `main` (F70, "To merge with main"). (1) The profile: the fixed cost (a long phrase inside a piece on `real-wildchat` and `real-swe-smith`), a long phrase over a cut on the full history, a phrase next to a trace id on the path of gate 4. (2) THE PRIMITIVES, THE TEST FIRST: T21 is written first, against primitives that are thin wrappers charging one step for each call (the rule of version 2), and it must FAIL there (a SEEK that walks skip entries and decodes a block for one step); then each primitive gets its charge of point 4 and T21 passes. No code of the direct path calls Tantivy but through them. (3) The recipe in runs in gate 4's `long` and B: T15's recipes of equal counts fail first on gate 4's expansion under the counting allocator; then every planted bug of gate 4 again. (4) The `Ask` with its two counts and the temporaries reserved, with T14 to T16. (5) `Narrow` (points 1 to 5) behind the policy, with T1 four ways from its first commit; then T2 to T13, T17, T18. (6) The items of point 6 that the profile shows, with T19. (7) The planted bugs N1 to N29. (8) The counts on the seven data sets; then the timed run of the main session, and the stop rule.

**Gate 4b, the next step: the columns of a segment kept across queries (PROPOSED, on paper; D195 to D197; from the profile of F77, 2026-12-03).**

*What the profile measured* (`results/anu72-step3/gate4b/profile/`: one warm process counts the 12 filters of one kind again and again, `sample` for 25 s; a short phrase next to a trace id; a busy machine, so proportions are a direction). The mean of one count, and the largest parts:

| Store | pieces off | pieces on, fuel of the code | pieces on, fuel of 10^8 |
|---|---|---|---|
| `real-swe-smith` | 132.5 us (cursors 108.6, column opens 11.8) | 2,181 us: the direct path stops for no fuel at its first segment, then gate 4's whole answer (cursors 946.7, cells and B 900.0, column opens 193.9, word lists 99.3) | 313.0 us (column opens 156.2, holds 56.7, cursors 50.7, the direct path 14.3, word lists 12.5, positions files 9.6, the allowance 4.7) |
| `small` | 26.6 us (cursors 8.7, column opens 8.9) | 106.1 us (column opens 55.9, cursors 15.6, gate 4's whole answer 10.7) | 136.7 us (column opens 98.0, cursors 8.3, holds 6.2, positions files 5.6) |

The cause is the COLUMN OPENS OF EACH QUERY, twice. (1) Their time: each query opens the 8 columns of the pieces (`p`, `o`, `r` of both text fields, `started_at`, `trace_id`) of EVERY segment it visits: the candidate's segment, and every segment the owner map of a trace hour walks. An open finds the column by its name in the columnar's directory (a stream of its sstable, `ColumnarReader::read_columns`), loads its codec (the header of each block of 512 values) and, for `trace_id`, its dictionary: 156 of 313 us on `real-swe-smith`, 98 of 137 on `small` (pieces off: 12 and 9). (2) Their charge: COLUMN OPEN is the bytes of a column / 3; the columns of one segment of `small` pass the fuel of a call (1,000,000 steps), so the direct path stops at its first segment and gate 4's whole answer runs after it (2,181 us on `real-swe-smith`). The next parts (`holds` 57 us, the positions files 10 us, the allowance 5 us) are smaller; the owner map of a trace hour made again for each query is the next candidate after this step.

*D195. `COLS`: the columns of a segment, kept in the reader state.* A part of the reader state of a segment (kind `COLS`, kept by segment id as `SegInfo` is, D183): the 8 columns of the pieces and the slices of the positions files of its two text fields. A segment's files never change, so the part is good for every searcher that holds the segment; it goes when the segment leaves the searchers and no query holds it (the prune with the mark "retired parts held", D192). `Ask.cols` becomes a look-up in the cache (an `Arc` held for the call). Gate 4's whole answer uses the same part. Made by the first query that needs it, in the direct path or in the whole answer:
- in the whole answer (free work, as today): made, reserved, kept; so after one cold query that falls back, the next query of the segment finds it warm;
- in the direct path: COLUMN OPEN paid for the part (D196) from the fuel of that call; with no fuel the direct path stops and the whole answer makes it.
- Memory: reserved BEFORE the open, in the 64 MiB of the store, by an estimate from the counts of D196: for each column, its blocks times the size of a block in memory, the blocks of its optional index, and the index of its dictionary. The estimate must be checked by a counting allocator (T22, below) for each codec the seven data sets have, cold and with four cold misses at once: with no such check the part is not built (as point 6 says). The same estimate is counted in `testing::state_parts` only after T22 shows it is at least what the open allocated.

*D196. A tighter safe charge of one open, read before it.* Paid once for a segment (when its `COLS` is made), not for each query:
- the look-up of the column by name in the columnar's directory: the bytes of the directory's sstable block that holds the name (a block is at most 4,000 bytes and one key: T21's rule of TEXT);
- a single-valued column (`started_at`, the ordinals of `trace_id`): its values are at most `max_doc`: at most `⌈max_doc / 512⌉` block headers, and `⌈max_doc / 65,536⌉ + 1` blocks of an optional index;
- a multi-valued column (`p`, `o`, `r`): the start offsets are `max_doc + 1` values (as above); the count of its values is `num_rows` of the `ColumnStats` at the head of its values, read first (`DynamicColumnHandle::file_slice`, the end of its index, the codec code, `ColumnStats`: public in tantivy-columnar 0.27 by the source; the order of these bytes to be checked at build by a test that compares it with the column it opens); if that route fails, the bytes of the column / 3 (today's bound);
- the dictionary of `trace_id`: its index has at most `⌈dictionary bytes / 4,000⌉ + 1` blocks (`column_and_dictionary_num_bytes` splits the bytes);
- T21 gets a case for each of these, against columns whose counts it knows.

*D197. The proof and the stop rule of this step.* Tests: T22 (the counting allocator against the estimate of `COLS`, each codec, cold and four cold misses at once); T19 (`a_retired_part_is_swept_later`, the sequence of D192); a query that makes `COLS` in the whole answer and the next one that finds it in the direct path (by the counts); the model test as it is (T1). Planted bugs: the part kept by kind only (N19); the part no longer counted while a query holds it (N20); the prune that skips while a retired part is held (N15); the charge of a multi-valued column by `max_doc` (its values can be more). The measure: the same profile loop, warm, and the first query after an open; the kinds of F77 on the seven data sets. STOP RULE: a phrase next to a trace id more than 1.5 times pieces off WARM on `real-swe-smith` or `small`, or one answer that differs: stop and report. Expected from the profile (not a result): `real-swe-smith` about 313 - 156 + 12 = 169 us (1.3 times pieces off), `small` about 137 - 98 - 6 + 9 = 42 us (1.6 times): `small` may still miss 1.5, and then the owner map of a trace hour (kept for a generation) is the next part to measure.

**Built (2026-12-03, F77): D195 and D196, with the tests and planted bugs of version 2; the warm stop rule of D197 holds (a short phrase next to a trace id 1.12 times pieces off on `real-swe-smith`, 0.99 on `small`).**

*D195 to D197, version 2 (after the review of 2026-12-03, `~/magpie-reviews/magpie-d195-design-review.md`: "build it after changes", four changes; this version replaces the three paragraphs above where they differ).*

1. **The preflight (D196) never calls an opener and never guesses from compressed bytes.** Only the 7 NUMERIC columns of the pieces are kept (`p_in`, `p_out`, `o_in`, `o_out`, `r_in`, `r_out`, `started_at`); the string column `trace_id` is NOT kept (its dictionary has no estimate that the source proves: a block's 4,000 bytes are before compression, and `column_and_dictionary_num_bytes` opens the column). It is opened for a query only when the query has no trace-id key, as today, and charged as today. For each numeric column, before any open: the column is found once in the columnar's directory (`dynamic_column_handles`, paid as a block of the directory: 64 + 2 × 4,000 + the bytes of its name), and the HANDLE IS KEPT for the open; then, through `DynamicColumnHandle::file_slice` (bytes of the mmap, no decode, no allocation but the slices): the last 4 bytes give the length of the index; the index starts with its cardinality byte (0 full, 1 optional: a VInt of `num_docs`, 2 multi-valued: format 2 only, an optional index whose `num_docs` is its first VInt, then the start offsets as u64 values: a codec byte and `ColumnStats`); the values start with a codec byte (0 bit-packed, 1 linear, 2 blockwise-linear) and `ColumnStats`, whose fourth VInt is `num_rows` (not `ColumnarReader::num_docs`). Accepted: format version 2 (every store of schema 12 is written by Tantivy 0.27; D211 refuses older stores), the three cardinalities and the three codecs. Anything else, or a length that does not check (an index longer than the column, a slice too short): the entry is DECLINED before any open (the direct path stops with no room; the whole answer opens the column for its query, uncached, as gate 4 did). The estimate: a constant for the reader objects; a blockwise-linear codec 2 × ⌈rows / 512⌉ × 64 bytes (the vector of blocks, and its copy into shared storage); an optional index 3 × (⌈num_docs / 65,536⌉ + 1) × 32 bytes (the vector of block metas grows, then is copied); the multi-valued index the sum of its optional index and its start offsets. The work: ⌈rows / 512⌉ block headers, ⌈num_docs / 65,536⌉ block metas, and 64 for the bytes read. The preflight itself is reserved (1 KiB a column) and paid before it runs. T22 (a counting allocator, its own test binary) opens every column of generated segments with each cardinality and codec (empty, full, optional, multi-valued, sparse values at high document numbers, counts at block borders, values above `max_doc`) and checks that the bytes allocated by an open are at most its estimate, and that the preflight allocates at most its reservation. Planted: a preflight that opens the column to learn its count; an estimate from the compressed bytes (bytes / 4,000).

2. **One acquisition path for every kept part** (`fast.rs` `cols_of`, `pos_of`): the reader state's own `part` (one builder: a `Making` slot; others wait for THAT builder, never for room; an error, a refusal or a panic takes the slot out and wakes them). A miss: the builder pays the preflight and the open from its tank (free in the whole answer), reserves BEFORE it opens, and returns a typed result: ready, no room, no fuel (an error is the error of the query). The direct path stops on no room or no fuel; the whole answer on no room falls back to the scan of its TARGET segment (as gate 4 does), never to an uncached duplicate. Every use goes through it: gate 4's B, D, cells, owner map and piece ends, and the direct path; the check "a recipe in the segment" PEEKS at the cache (no build; a store with no pieces never builds a part) and else opens `r` for that check only, as gate 4 does (an accounted baseline cost). A query whose fuel is out takes the whole answer BEFORE any check. The positions: a separate part (`POS`) of a segment with an OPTIONAL slice for each text field (a segment may have postings in one field only); a missing slice is an error only when a term of that field has positions. A query keeps an `Arc` of each part it used until it ends (pinned for the call: they are not evicted while it runs). Under pressure only unheld parts go; a part larger than the budget is refused before its open. The 64 MiB are for each open store (`ReaderState`), not for a server: 100 open tenants may hold 6.25 GiB of charged state (arithmetic, not measured); nothing here is a server-wide budget.

3. **The key is the segment id** (the columns and positions files of a segment never change; the alive bits are not in a part): a part is found only through a `SegmentReader` of the query's own searcher (never the newest searcher of the store), so an old query may use a segment that left the newest searcher, and a new query never sees a segment that is not in its own. The prune runs ONCE for each query (the direct path too) and takes out the unheld parts of segments that left that query's searcher; a part made late by an old query, after a newer prune, goes at the next query's prune (no retirement mark is needed while the prune runs for each query). Tests: a delete-only commit (the same segment id, another alive set: a hit, and the answers follow each query's live set); a merge (`purge_deleted`, new segment ids and ordinals) between two queries; a read-only store refreshed between queries; an old query held across a merge, which builds its part late; the parts of gone segments swept after the last holder ends; a segment with input only and one with output only. Planted: a part looked up through the newest searcher; no prune in the direct path; a missing positions slice of an unused field taken as damage.

4. **D197 is an intermediate WARM experiment**, not a cold promise and not the acceptance of D193 (its seven data sets, kinds and exclusions stand; pieces stay off by default). The first query after an open, a merge or an eviction pays the preflight and the opens (and, if its fuel cannot pay them, the whole answer after the abandoned direct work); it is measured apart, with the counts of hits, misses, opens and reserved bytes. STOP RULE: a short phrase next to a trace id more than 1.5 times pieces off WARM on `real-swe-smith` or `small`, or one answer OR ERROR that differs. If `small` stays above it, the remaining `holds` time is split (the trace list, the time filter, the own runs, the sort, the anchor index, the piece ends, the matching) and measured before any other cache is proposed; an owner map kept across queries would need the identity of the whole spans searcher, not a segment id.

**After the code reviews of 2026-12-03 (D198, D199; F77 "The fixes of the two reviews"; `~/magpie-reviews/magpie-g4-review-a.md`, `-b.md`).** Both said "do not merge"; each finding below has a test that failed first.
- *A memo keys by everything its content depends on (D198).* The direct path keeps ONE work (`DWork`) for both text fields of a part, and each field chooses its own anchor (its rarest word there); the anchor index holds the places of one word, so its key is (trace, hour, anchor word), not (trace, hour) (A1: the output read the input's places; missing and invented matches, and a delete by a trace filter that deleted a trace that does not match). The other memos were read for the same fault and carry their whole identity: the owner map (trace, hour: both fields, no word), the piece ends (segment, document, field), the places and cursors (segment, document or field, word index inside one part's work), the cells (segment, field, inside one part), the kept parts (segment id, kind), the scan's resolver (a piece number is unique in a store). D303's memo of a call (gate 4c) must key the same way.
- *Every buffer is reserved before it grows (B1).* The direct path: its cursors (`CURSOR_BYTES`), positions (`tf`), match starts (`p_min`), the flags of the keys, the range and the parts, the texts of trace ids and their map; the answer list keeps a lease split from the work while its scorer lives (`Lease::split`). Gate 4: the matcher's positions and starts (a room callback; no room: the scan answers the segment), D's candidates and stitch positions. Tantivy's own list blocks stay the named exception of point 5. *The re-review of `66a4ba7` (2026-12-04, MAJOR 1):* `Lists` (one for each field of a part) made its two arrays of cursor slots and its places for each different word with no reservation (a phrase of 3,000 absent words: 5.6 MB four times under the 4 MiB allowance); `Lists::new` now reserves its slots, places and the requirements of the phrase before it builds them, and a refusal is a stop. The list of keys, the trace-key text, the anchor's frequencies and the key of `holds` too. `tests/alloc_direct.rs` counts what the direct path's thread allocates (warm segments).
- *A request count is taken in one step (B2).* `fast::admit`: a compare-and-swap on the call's count, then the store; when the store refuses, the count gives its bytes back. Both counts (direct, search) use it.
- *Every primitive is paid before its work, by a bound of it (B3, D199).* The new rows of the table of point 4 (BLOCKS, DIRECTORY, OFFSETS, HEAD, and TEXT by the largest block); KEYS is gone. COLUMN OPEN of D196: 4 steps for each block of a blockwise-linear column (a line of two VInts and a bit width, then the blocks walked again: `blockwise_linear.rs`, `load`), 2 for each block of an optional index (`deserialize_optional_index_block_metadatas`). *The re-review of `66a4ba7` (2026-12-04, MAJOR 2):* the check "a segment has a recipe in this field" on a cold segment (no kept columns) is paid too: DIRECTORY for the recipe column's name from the call's fuel, then the preflight's header reads (`look_column`); the count of values is in the header (`ColumnStats::num_rows`), so the column is not opened. No fuel: the stop for no fuel. A layout the preflight declines: the whole answer. The whole answer (free work) asks the same check with a free tank. The cost: 16,352 steps for each field, on each call for a segment with no recipe (nothing keeps that answer), about 3.3% of the fuel of 1,000,000 for each such segment.
- *Left as named limits (F77):* the error order with the text last (A2: a key that is not in a segment hides the expansion error of a later `contains`); D171's forced collision (A3: the fast word path trusts W, the scan rebuilds the owner's bytes); cell construction with no unwind guard, the prune only from text queries, the memory of many stores and calls at once (review B, "later"). In ANU-81.

#### Gate 4c. A phrase next to a key with a long list (PROPOSED, on paper; D300 to D307; 2026-12-03)

**Status: DESIGN, version 2 after its review ("build it after changes", 2026-12-03): the block "Gate 4c, version 2" below replaces the paragraphs where they differ; being built in the review's smaller order.** (Version 1: Written while Codex reviews the branch `b22bf10..9df2fe7`; no code changes before that review is closed.) The name: in gate 4b, "4c" was the push of a trace id into the span joins (D194); that item is called **4d** from now on (its text is unchanged).

**Why** (F77, the full measure after D195: 1,862 queries on the seven data sets, 0 answers differ, rough clocks of a busy machine). A phrase next to a key is fast where the key's list in a segment is short (a trace id on `small`, `heavy`, `real-wildchat`, `real-lmcache`: at most 1.48 times pieces off), and slow where it is long: a phrase next to a user id up to 14.03 times (`small`), 9.83 (`real-swe-smith`), 4.54 (`real-lmcache-new`), 3.35 (`heavy`); a phrase next to an agent trace of about 1,000 spans 2.57 (`real-lmcache-new`) and 2.64 (`real-swe-smith`, long). The counts of one call (each query of the measure made 12 calls; `search-gate4b-full-<set>.json`):

| Data set, kind | count on / off | candidates a call | of them to `holds` | answers of the direct path | segments a call: direct, whole answer by the choice, stopped for no fuel |
|---|---|---|---|---|---|
| `small`, a phrase of 2 to 6 words + user id | 14.03 | 152.8 | 37.8 | 0.83 | 2.00, 1.00, 0 |
| `small`, a phrase of 10 to 20 words + user id | 8.36 | 206.2 | 47.8 | 0.58 | 2.00, 1.00, 0 |
| `real-swe-smith`, a phrase of 2 to 6 words + user id | 6.29 | 325.8 | 73.1 | 0.22 | 0.94, 0.08, 0.93 |
| `real-swe-smith`, a phrase of 10 to 20 words + user id | 9.83 | 353.3 | 85.7 | 0.69 | 0.96, 0, 0.98 |
| `real-lmcache-new`, a phrase of 2 to 6 words + user id | 4.53 | 212.9 | 48.2 | 9.83 | 1.49, 0, 0.09 |
| `real-lmcache-new`, a phrase of 2 to 6 words + trace id | 2.57 | 67.4 | 19.6 | 7.67 | 1.00, 0, 0 |
| `real-swe-smith`, a phrase of 10 to 20 words + trace id | 2.64 | 81.8 | 30.6 | 4.08 | 1.00, 0, 0 |
| (fast) `small`, a phrase of 2 to 6 words + trace id | 0.76 | 10.5 | 2.9 | 3.25 | 1.00, 0, 0 |
| (fast) `real-wildchat`, a phrase of 2 to 6 words + trace id | 0.32 | 6.1 | 0.4 | 1.50 | 1.00, 0, 0 |

What the code does with those candidates (read in `narrow.rs` and `fast.rs` at `9df2fe7`):
- F1. The candidates are the WHOLE list of the shortest key in the segment whenever its `doc_freq` is at most `T` (1,024), however rare the words of the phrase are (`choose_and_test`). Where the key's list is longer than `T`, gate 4's whole answer answers the segment (`small`: one of its 3 segments in every call), the path of F70's 13 times.
- F2. A candidate with a pointer in the field goes straight to `holds` for a phrase (`direct`, the arm `(Kind::Phrase, true)`): no check that the words of the phrase are in its own list or its W list. The candidates with no pointer are refused cheaply (a SEEK in the own list of each word: `Lists::phrase`). On `small`, 99% of the candidates of a user phrase are refused; a quarter of them by `holds`.
- F3. `holds` needs the owner map and the anchor index of the candidate's trace hour: a WALK of the trace's list in every segment, the VALUES of `p` and `o`, a SORT, the POSITIONS of the anchor word in each owner. The spans of a user are in many traces and hours, so a call makes one map and one index for each trace hour of its candidates with a pointer.
- F4. With no trace-id key, each call opens the `trace_id` column of each segment where a candidate reaches `holds` (`Ids::of`; not kept since D195 version 2), charged by its bytes / 3, and streams its whole dictionary once to find the longest id (KEYS, the charge of TEXT). Only the user kinds stop for no fuel (0.93 to 0.98 segments a call on `real-swe-smith`; 12 to 439 segments in a run of the measure, by data set); a trace key gives the id as text and never opens that column. That this charge is the cause of the stops is LIKELY, NOT MEASURED (a user kind also makes more maps and tests more candidates): step 0 splits the fuel of a stopped call by primitive (`testing::fuel_log`). After a stop, the whole answer works the segment again.
- F5. The memo of `holds` (maps, anchor indexes, places, cursors) lives in a `DWork` of ONE segment and ONE part (`direct`: `work` is made inside the loop of the parts). A trace hour whose candidates are in several segments gets its map, its anchor index and its places made again for each segment.
- F6. Every growth of a reservation takes the one lock of the reader state's cache (`ReaderState::grow` and `reserve` take `lock(&self.cache)`; the direct path grows through `room_in`, `work_room`, `map_room` several times for each candidate: the runs of its recipe in a new `Vec`, each new entry of places, each cursor), and so does each look-up of a kept part (`part`, `peek`). Pieces off reserves nothing. `Store::count` runs on one thread (`s.search`, no executor).

**D300. The start: the shorter of the key's list and the rarest word's lists.** For an eligible level (point 1 of 4b, unchanged) and a segment:
- `k` = the smallest `doc_freq` of the keys (as today: one LOOK for each key).
- For each text part and each word `v` that it REQUIRES (`part.uniq`: the words whose own lists `Lists::phrase` requires today; one word for a part of one word): `c(v)` = the sum of four `doc_freq`: the own list and the W list of `v` in the input field and in the output field (four LOOKs, paid from the fuel; the LOOKs of `anchor` today are two of them: one table of term infos for the segment and the call, so no word is looked up twice). `c` = the smallest `c(v)` over all parts and words; `u` its word, `P` its part.
- The choice: `min(k, c) > T`: the whole answer (as today). Else the START is the key when `k <= c`, else the word `u`.
- WHY IT IS SAFE (the candidates hold every answer). The key: as today (a key is a mandatory term of the level). The word: a part holds when its input or its output holds; a phrase or a word holds in a field only when each of its required words is in the field's text; by I2 a word of a text is in the field's own list or in its W list (a text with no pointer has no W; a text with a pointer has the words of its pointers in W). So every answer of `P`, and so of the level, is in the union of the four lists of `u`. `doc_freq` counts deleted documents too: `c(v)` is an upper bound of the live candidates, as `k` is (point 3 of 4b). A word that is in no list of the segment: `c = 0`, no answer in the segment (as the whole answer).
- THE WORD START. A WALK of each of the four lists (live documents, the alive bits); a MERGE of the four into one sorted list with no duplicate, each candidate with two bits: "`u` is in the input lists", "`u` is in the output lists"; a field whose bit is 0 is not tested for `P` (it cannot hold). Then EVERY key by a cursor and a SEEK to each candidate (the shortest key too: it is no longer the source), then the range (VALUE), then the parts (as today, with D301). Charged before: the four WALKs (`⌈df / 128⌉ × 256 + 2 df` each) and a new primitive UNION (`(Σ df) × 4`: a merge of four sorted lists, at most three compares and one move for each entry; T21 gets its case). Reserved before: `(Σ df) × 5` bytes (a number and the bits).
- The cost of the choice is the LOOKs only (four for each required word, one for each key), as today's choice is the LOOKs of the keys. `T` keeps its meaning: the most candidates the direct path takes in a segment. No probe, no walk before the choice.
- The test policy gets a START (`testing::narrow_start(Adaptive | Key | Word)`): `Key` and `Word` force the start on every segment where the level is eligible, so the model test can ask every query from both starts (D306).
- An inherited limit, named: D171 (a collision of identities over two batches: 2^-128, or a test hook) can break I2, and then the word start (and D301) may miss a match that the scan finds. Today the direct path reads W for a part of one word only; D300 and D301 read it for phrases too. The same limit as gate 4's `Word` and `Within`; not a case a normal client meets (ANU-81 rule).

**D301. The word check before `holds`.** For a candidate `d`, a phrase part, and a field `f` where `d` has a pointer: before its recipe, its trace id, the owner map, the anchor index and `holds`, each required word `v` of the part (rarest first, by `c(v)`; `u` is skipped when the word start's bit already says yes) must be in `d`'s own list or its W list of `f`: a SEEK on each (two cursors for each field and word, made once for the segment in the call; the candidates go forward, so the cursors do). The first word that is in neither: the field does not hold, and none of the costly work is done. A necessary condition by I2 (as in D300); no answer changes. Charges: the OPENs once (W lists have no positions), SEEK 384 (own) and 256 (W). For a field with no pointer, nothing changes (`Lists::phrase` already asks the own lists). How many refusals of `holds` it moves before `holds` is NOT known: step 0 counts it on the seven data sets before any other code (an agent's history repeats its texts, so in a user's spans the common words of a phrase may be in most W lists).

**D302. The trace id of a candidate with no trace-id key.** Two parts, each with its own proof:
- (a) The `trace_id` column kept in `COLS` once its memory is proven. By the source (tantivy-columnar and tantivy-sstable 0.27): a string column is its dictionary, then the column of ordinals, then 4 bytes with the length of the dictionary (`column/serialize.rs`, `open_column_bytes`); a dictionary is written in sstable version 3 (`lib.rs`, `SSTABLE_VERSION = 3`); `Dictionary::open` reads a footer of 20 bytes (the index offset, the count of terms, the version) and keeps the index as slices of the file: an FST over `OwnedBytes` (tantivy-fst 0.5 `Fst::new` reads its head and tail only) and a `BlockAddrStore` over bytes (`index/v3.rs`, `load` and `BlockAddrStore::open`): no list is allocated for each block (version 2 did: `index/v2.rs`, `load`, a `BlockMeta` with its last key for each block). So the open of the dictionary allocates a size that does not grow with its terms, by the source. The preflight (D196's way: `file_slice`, no open) reads the 4 bytes of the length, then the 20 bytes of the dictionary's footer, and accepts version 3 only; the ordinals are a numeric column (D196's rules). T22 gets the case: the counting allocator for dictionaries of 1 to 100,000 ids, where what the open allocates must be at most the estimate and must not grow with the ids. Until T22 passes, today's open for each call stays (and so its charge).
- (b) The longest id of a segment (for the charge of TEXT) is kept with the column: one KEYS stream for the life of the segment, not one for each call.
- The text of one ordinal (`ord_to_str`) decodes one block of the dictionary for each call and ordinal (a temporary buffer: reserved by T21's rule of TEXT, a block of at most 4,000 bytes and one key; to check at build). D301 moves it after the word check: only candidates that reach `holds` need their trace id.

**D303. One memo for a call** (a word's places within one query). The owner maps and anchor indexes (key: the trace, the hour, the field and the anchor word), the places of a word in an owner (key: the segment id, the document, the field, the word) and the cursors of places (key: the segment id, the field, the word) move from the `DWork` of one segment and part (F5) to the call's `Ask`, shared by every segment, part and worker of the call. Each entry is made once, through a making slot as the reader state's `part` does (a worker waits only for the maker of THAT entry, never for room; an error or a stop takes the slot out and wakes the others). Each entry is reserved in the call's `direct` count before it is made. Any stop of the direct path (no fuel, no room) drops the whole memo of the call, its leases first, before the whole answer runs (point 2 step 5 of 4b stays true: no lease of the direct path lives while `whole'` runs); with no fuel, every later segment takes `whole'` with no try (as today), so nothing is lost. The memo dies with the call. Its lock is the call's own (workers of one call only), not the reader state's.

**D304. A word's places in a span kept across queries.** A map of the reader state, `PLACES`: key (segment id, document, field, word), value the positions of the word in that document (`u32`). Why the segment id is enough (as D195): the postings and positions of a segment never change; a delete changes the alive bits, which `PLACES` does not hold (`holds` reads the alive bits of the owners in the map of the call); a merge makes new segment ids, so old keys are never asked again and the prune of each query sweeps them after the last holder. Room: inside the 64 MiB of the store, with a cap of its own (`PLACES_BUDGET`, 8 MiB to start, set by the measure) so that places never push out `COLS` or `SEG_INFO`; each entry reserved before its insert (`tf × 4`, the key, its share of the table by the `table` rule of `fast.rs`); an entry with `tf > 4,096` is never kept (it lives in the memo of the call only); the oldest unheld entries go first under pressure. Its own lock, in 16 shards by the hash of the key (D305: not the cache's lock). Made only from the direct path's own reads (POSITIONS paid in the call that makes it; a hit costs one look-up, charged as an entry of a map).
- BUILT ONLY IF both: (1) the profile after D300 to D303 still shows places as the largest part of a warm query; (2) on the queries of F77 asked ONCE each in one process (no repeats, so no warm loop flatters it), the steps that hits save are more than the bytes and look-ups the entries cost (a count). Else D303 is the whole answer to "keep a word's places", and D304 stays on paper. The anchor index and the owner map are NOT kept across queries: a map spans every segment of the searcher and changes with a new segment of its trace hour (D197 version 2: it needs the identity of the whole searcher).

**D305. Why four calls at once are slower, and what to profile.** The numbers (F77, cold table, median of 3): one call alone 1.00 (`small`) and 0.86 (`real-swe-smith`) times pieces off; four calls at once 1.77 and 2.25. Pieces off gains from four threads (`small`: 30.8 us a query alone, 20.4 wall time a query with four; `real-swe-smith`: 150.3 and 52.8); pieces on gains little or nothing (`small`: 30.8 and 35.9, so four calls do LESS work in a second than one call alone; `real-swe-smith`: 128.6 and 119.0). That is the sign of a shared lock or a shared line of memory, not of more work (each call does the same work as alone). What four calls share, by the code: (H1) the one lock of the reader state's cache, taken by every growth of a reservation and every look-up of a kept part (F6), several times for each candidate; (H2) the counts: `ReaderState::count` does two atomic adds (the store's counts and the process-wide `FAST_DONE`), several for each candidate, on lines that four cores write; (H3) the allocator: a new `Vec` for the runs of each candidate's recipe, the hash maps of the memo; (H4) `used`, the byte count of the store (today under the lock of H1).
- THE PROFILE (step 0; test-only code, after the review): `tests/real_search.rs` `profile` with `PROFILE_THREADS=4` (four threads count the filters in a loop; one process, one store), `sample` for 25 s, on `small` and `real-swe-smith`, a short phrase next to a trace id and next to a user id, pieces on and off, and one thread for each as the control. The table by category of `profile-table.py`, plus: the waits (`__psynch_mutexwait`, `_pthread_mutex_firstfit_lock_slow`, `os_unfair_lock_lock_with_options`) with the frames that wait (`ReaderState::grow`, `reserve`, `part`, `peek`, `malloc`), and the own time of `count`. A test-only count of the acquisitions of the cache lock for each call (expected: the growths and the look-ups). Experiments in a scratch copy only (never product code): the counts off (H2); the growths with no lock (H1, unsafe, to measure only).
- THE REMEDIES, chosen by the profile, each with its proof: (R1, for H1) a lease takes its room in CHUNKS: 64 KiB at a time from the store under one lock, then its growths from the chunk with no lock; what is left goes back when the lease drops. The 64 MiB rule holds (a chunk is reserved before use); the room held and not used is at most one chunk for each live lease (named; four calls: 256 KiB). (R2, for H1 and H4) the fast path of `take` with no lock: a compare-and-swap on `used` while the total stays under the budget; the lock only to evict. (R3, for H2) the counts of a call summed in the call and added once at its end. (R4, for H3) one buffer of the call for the runs of a recipe, reused for each candidate (its capacity reserved once). The kept parts are looked up once for each segment and call (they are already `Arc`s held for the call).

**D306. The proof and the stop rule.**

Tests (each against the control with pieces off and the scan; each must fail without its rule):
- T1 (the model test) asks every text query SIX ways: the four of 4b, and the policy `Direct` with the start forced to `Key` and to `Word`. The generator makes keys with long lists: a user with spans in many traces and hours, a trace with more spans than `T` (set small by the hook), and phrases with a rare and a common word. Floors on the new counts: segments started by the word, candidates refused by the word check (D301), maps of the memo found made (D303).
- T21 gets UNION and the four LOOKs of a word: their charge is at least their work (it fails on a UNION charged one step for each list).
- T23 `the_start_is_the_shorter_list`: a segment where the key's list is longer than `T` and the word is rare (the start is the word: candidates at most `c`); the key short and the word common (the key); `k = c`; a word in no list (no answer, no walk); deleted documents in both; the answers the same from both starts.
- T24 `the_word_start_unites_four_lists`: the word only in the own input list, only in W of the input, only in the own output list, only in W of the output, in both fields; a document in two lists is one candidate; the bits of a field with no `u` skip that field (by the counts).
- T25 `the_word_check_before_holds`: candidates with a pointer that miss one word in both lists of the field are refused with no owner map, no anchor index and no trace id made (by the counts and `testing::fuel_log`); a candidate with every word in W and no match goes to `holds` and is refused there; a word only in the own list of a text with a pointer (a new piece) passes the check.
- T26 `one_memo_for_a_call`: one trace hour with candidates in three segments and four workers: its map and anchor index made once in the call; every entry reserved before it is made; a stop drops the memo before `whole'` (`state_used` holds only the parts of `whole'`); two calls never share a memo.
- T27 (only if D304 is built) `places_kept_across_queries`: hits after a first query; after a delete-only commit (the same segment id: hits, and the answers follow the new alive bits); after a merge (new ids: misses, the old entries swept after the last holder); the cap: an entry with `tf > 4,096` not kept; the counting allocator: an entry allocates at most its reservation.
- T28 `four_calls_keep_the_budget` (with D305's remedies): four threads, tight budgets: the store's count never passes 64 MiB, every chunk and lease goes back (`state_used` is the kept parts at the end), the counts sum right; and the count of cache-lock acquisitions of one call is bounded by a constant for each segment, not by its candidates.

Planted bugs (each in a scratch copy, seen to fail, put back; rows `"step": "gate 4c"`; the semantic ones run with T1 on `Direct`, so a fallback cannot hide them):
N36 the word start walks the own lists only (no W); N37 the word start walks one field only; N38 `c(v)` from the own list only (the choice is wrong, the answers right: caught by T23's counts); N39 the start word taken among words the phrase does not require (an escape variant, a word too long to index); N40 the word check refuses a word that is only in W; N41 the word check reads the lists of the other field; N42 a candidate in two lists kept twice; N43 the shortest key not SEEKed when the start is the word; N44 the memo of a call keyed by the trace only (not the hour, the field or the anchor word); N45 the memo kept across calls (stale after a commit); N46 the memo not dropped at a stop (a lease lives while `whole'` runs); N47 `PLACES` keyed with no field (or no segment id); N48 a `PLACES` entry no longer counted while a query holds it; N49 a chunk not given back when its lease drops; N50 the fast path of `take` checks and adds in two steps (four threads pass the budget); N51 the counts of a call lost at its end; N52 the trace id of a candidate read from a kept `trace_id` column of another segment. Variants that must pass: V6 the start always the key; V7 the start always the word; V8 the word check off (the answers the same, slower).

The measure (the counts on any machine; the times by the main session on a quiet machine, the merged build, pieces on against off, back to back, the seven data sets): the 27 kinds of F77; the largest user and the largest trace of each set; a user with spans in many traces; `k` and `c` at `T - 1`, `T`, `T + 1`; a store with many deleted documents; warm, the first query after a refresh, a merge and an open, and four calls at once (with the memory of the process), each query with its ratio and its time.

**STOP RULE** (each of the count, the list of 50 and the count on 4 threads, on real data, timed on a quiet machine): a phrase next to a user id more than 3 times pieces off; a phrase next to a trace id more than 1.5 times; any kind more than 3 times; one answer or error that differs. Out of the rule by name, as in D193: `contains` of several words (gate 5) and a long phrase over a cut on the full history (its remedy is designed before gate 5). Already over 3 by the direction of F77 and NOT changed by 4c (no key, so no direct path): with no filter on `real-swe-smith`, a long phrase over a cut 4.87 and one word 3.01; a long phrase next to the hour 3.17. If the timed run confirms them, the stop rule is hit by kinds that 4c does not touch (D307).

**D307. What could make it impossible, and the fallback.**
- The word check refuses few candidates: the spans of a user hold the same history again and again, so every word of a phrase is in most W lists, and `holds` still runs for most candidates. Then the cost is `holds` itself, and the next steps are D303 and D304; if those are not enough, the last remedy is a change of the file format (positions for the words of W, so that a phrase is tested in W as in an own list: a new schema, its disk cost measured first, D80's choice again), on paper before any code.
- Both lists are long in a segment (a busy user and a common word): `min(k, c) > T`, and the whole answer of gate 4 answers it at gate 4's cost (F70: up to 13 times). D300 cannot help there; only the timed run says how often real queries meet it.
- `doc_freq` is far above the live candidates (many deleted documents): only a cost, never an answer; the fuel bounds it, and the whole answer is the fallback.
- The dictionary of `trace_id` cannot be proven (T22 fails, or a store has an sstable of another version): today's open for each call stays, and a user kind keeps its column open in every call; then the remedy is to need the trace id less (D301 first), and the stop rule may stay hit for user kinds.
- The profile of D305 shows no lock and no shared line (the allocator, or memory bandwidth): the remedies of D305 do not apply; R4 (fewer allocations) is then the first, and the cause is measured again before more code.
- The kinds with no key that are over 3 times (above) are gate 4's whole answer: 4c alone cannot pass "every kind at most 3 times". Their remedy is its own design (the profile of a long phrase over a cut), and the report says so.
- The busy machine: every number of F77 is a direction; on a quiet machine the misses may be smaller or larger.
- THE FALLBACK FOR THE PRODUCT: pieces stay off by default (as today). A store that turns them on gets right answers on every path (1,862 queries, 0 differ), and the slow kinds stay slow; D187's rule stands ("the option stays off where search matters, and FINDINGS says why").

**Build order** (after the review of the branch is closed). (0) The counts and the profile, test-only code: how many candidates that `holds` refuses miss a word in both lists of their field (D301's yield) on the seven data sets; how many trace hours a user phrase opens in a call; the profile of a phrase next to a user id on `small` and `real-swe-smith`, one thread and four (D305). (1) T21's cases (UNION, the four LOOKs), failing first. (2) D301 alone, with T25 and its planted bugs; the counts again. (3) D300 with T23, T24, the start policy and T1 six ways. (4) D302 (a) after T22's dictionary case passes; (b) with it. (5) D305's remedies that its profile names, with T28. (6) D303 with T26. (7) D304 only on its two conditions, with T27. (8) The planted bugs N36 to N52 and V6 to V8. (9) The full measure on the seven data sets, then the timed run, and the stop rule.

**Gate 4c, version 2 (after the review of 2026-12-03, `~/magpie-reviews/magpie-gate4c-design-review.md`, Codex Astra, read-only at `872de6a`: "build it after changes"; this version replaces the paragraphs above where they differ).**

*What the review checked sound.* The candidate rule of D300 and the word check of D301: for a required word `v` of a part, `U(v)` (its own and W lists of both text fields in the segment) holds every answer of the part, and so of the flat level (safe cuts keep the tokens: C1; I2 puts each word of a field's text in its own list or its W list); checking every key, the range and today's matcher after the enumeration keeps the answers exact, whichever word the estimate picks. A field's check is own OR W, NEVER W alone (W leaves out a word that the own text already has, and W can be empty with pointers). Escape variants: both forms at one offset are required (`Part.words` keeps both, `uniq` drops only repeated strings), so either can start. Copies: repeated DocIds of the segment merge into one candidate with the OR of their field bits; two physical copies of one span id stay two candidates. Scope: flat levels only (a word or key of an `or` branch or under `not` never narrows a sibling or the parent). D171 stays the named, inherited limit.

*Already done since `872de6a` by the fixes of the code reviews (F77, D198, D199).* Both request counts of a call (direct, search) admit in one compare-and-swap with rollback (B2). KEYS is gone: BLOCKS reads the block headers of the trace-id dictionary (each block's length, mode and zstd frame content size), paid by its bytes before; TEXT is paid by the largest decompressed block before the decode; the decompressed block and each text are reserved before (B3, B1).

1. **D303 (one memo for a call), version 2: CONDITIONAL, and with an explicit contract.** Built only if a count shows duplicate work across the segments and parts of one call (the count first: owner maps, anchor indexes and places made more than once for one key in a call, on the seven data sets). The contract: (a) only IMMUTABLE entries are shared (owner maps, anchor indexes, piece ends, position vectors); postings cursors stay local to their worker (a shared cursor would need exclusive access for its whole reopen, seek and positions read, the backwards reopen included). (b) Keys: the memo is tied to ONE held spans searcher (the snapshot is implicit); owner map = (trace, hour), its content both owner fields; anchor index = (trace, hour, the anchor word's BYTES) (never the part-local index `u`, never a segment ordinal across snapshots); piece ends = (segment id, document, owner field); positions = (segment id, document, field, word bytes). (c) Ownership: each entry has its own lease, held by its `Arc` until its last holder lets go; there is no promise that "the whole memo is gone" while another worker still holds an entry. (d) A stop (no fuel OR no room) CANCELS the memo of the call: it sets `Ask.out` (a stop for room sets it too, which today's code does not), no new builder starts, a builder that ends after the cancel drops its entry instead of publishing it (a generation is checked at publication), and the workers that hold entries let them go at their next paid step. Their leases may overlap the fallback of another worker of the same call: bounded by the entries already built, and named. Nobody waits for another worker or for memory while holding a memo or cache lock; an error or a panic of a builder takes its slot out and wakes its waiters (as D195); a read error stays an error. T26, version 2: a worker A held after it pins an entry and again just before it publishes; a worker B stopped once for no fuel and once for no room; the accounting, the cancel, the wakeups and the fallback checked; owner documents driven in a descending, interleaved order through shared words; two parts with different words at the same local `u`; different anchors across fields and segments.

2. **D302 (the trace id of a candidate with no trace key), version 2.** (a) A LAZY component of its own, acquired through the D195 one-builder path (kind `TRACE_IDS`), never in the eager seven-column `COLS` (a query with a trace key never needs it, and must not pay it); an estimate that the preflight cannot give leaves `COLS` usable and the query on today's path; a refusal keeps D195's three outcomes (no fuel, no room, an error); "once for the segment's life" means once for each resident construction (an eviction can require a new, charged build). (b) Its memory has two components, tested apart and then together (T22): the dictionary open (sstable version 3: an FST over `OwnedBytes` and a `BlockAddrStore` over bytes: a fixed heap size by the source, to be shown by the counting allocator for 1 to 100,000 ids) and the column of ordinals (D196's codec and index estimate: it grows with the rows). (c) The decode route (built by B3 for the per-call path, now with its proof): no entry walk; BLOCKS before (paid by the dictionary bytes); TEXT before each decode (the largest decompressed block); reserved before each decode: the decompressed block (one at a time), the text, its memo entry, AND the zstd decompression context that `read_block` creates for a compressed block (`Decompressor::new()`; its size measured by the counting allocator; B3 did not reserve it: a gap that this version names, fixed with D302); a block whose frame gives no content size is charged and reserved at 1 MiB (the room `read_block` reserves then) or the component declines. Tests: compressible and incompressible dictionaries, long ids and ids with long common prefixes, block boundaries, a cold acquisition, four simultaneous misses, a refusal before the decode (a fuel or a budget just too small), a failure during the construction; T21 counts the actual decode work from the dictionary (as `tests/fuel.rs`), T22 the temporary peak and the retained bytes.

3. **D300 (the start), version 2: one candidate stream, and an honest cost.** The union is FOUR STREAMING cursors (the own and W lists of the start word in both fields, Basic: document numbers only), each reserved (`CURSOR_BYTES`) and paid as an OPEN, advanced together by a four-way merge into ONE output list of `(DocId, field bits)`, 8 bytes an entry with its alignment, reserved before at `Σ df` entries (checked arithmetic; the start word is chosen only when `Σ df <= T`, so at most 8 KiB); the merge is charged before (each cursor's WALK, and UNION: at most 4 compares and one move for each entry: `5 × Σ df`) and validated by T21 against the merge loop's own counted compares (`Meter::within`), not against a second copy of the formula. Its own output only: no materialized input lists. The term infos: one memo for the segment and the call, key (field, word), its capacity reserved and each LOOK paid; the choice, `Lists` and `anchor` share it. THE PLANNER: a known-short key starts at once (`k <= 16`: the key's list is cheaper than four LOOKs a word; counted); else the word LOOKs run under their own allowance (at most 4 LOOKs for each required word of the parts; a level whose parts have more than 64 words takes the key with no word estimate; counted). A wrong estimate costs at most the prepaid speculative work: the contract is `whole' + prepaid speculative work`, NOT "at most today's cost", and the measure reports the old fast short-key cases next to the long-list wins. The field bits of the start word restrict only its own part P; every other part is tested in both fields, as today.

4. **D305 (four calls at once), version 2.** Profile first, 1 against 4 callers: per phase the counts of the direct path, the whole answer and the scan, the stops for no room and no fuel, the builds and hits of kept parts, the waits for a builder and for the scan, the bytes pinned and reserved, the cursor opens and reopens, and the lock frames and acquisition counts; the cold harness compares EVERY worker's answers outside the timed section, with a start barrier, and fails on an error (the version that F77 used discarded the four workers' counts). Then only the remedy that the profile names. Every enforced total admits in one step with a rollback: the request counts (done, B2); the store's `used` (a lock-free path for it must coordinate with its evicting path: both change `used` by compare-and-swap; the eviction runs under the lock, then the admission is tried again); a PLACES cap if D304 is built. Chunked leases: the slack is a chunk for each ACTIVE ARENA (a meter is an arena, and one call has several: the candidates' meter and a work meter for each active segment and part), not a chunk for each call; refills grow with the bytes reserved; a request larger than what a chunk has left takes exactly what it needs. Scratch buffers (the runs of a recipe) are one for each worker, never one shared by a call. T28, version 2: four independent calls AND one call with several segment workers; the request counts and the actual allocation; a forced simultaneous admission at the boundary (B2's hook); the bound stated as it is built (the acquisitions for each acquired component plus the arena refills), and the reduction measured.

5. **D304 (places across queries), version 2: DEFERRED** (the review's small first build; no code). If it is built: PLACES admits without evicting other kinds (it evicts only PLACES entries), or the eviction is allowed and its cost measured; the entries being built, resident and pinned after retirement all count against its cap; a persistent copy is reserved before it is made, or an already reserved immutable buffer is transferred with no moment when no budget owns it; one builder for each key; the lock order is a shard, then the global count (never the reverse); with every entry pinned, a refusal (no wait); the lease lives until the last holder lets go, also after a prune; T27 gets D195's late publication by an old snapshot. Its prerequisites are reported apart (no unlike units): OPENs, SEEKs and POSITIONS avoided, look-ups, builds and evictions added, the peak bytes, the end-to-end time; each distinct filter asked once from an empty PLACES in a declared order, and a stream with little reuse. F77's 51.9 us of "places" includes cursor opens, seeks and maps: the positions read alone is 1.6 us, so the category is no promised saving.

6. **D306 (the proof), version 2.** In addition to the tests above: the old T3, T4, T5, T7, T8 cases under BOTH forced starts, each with a positive and a negative count of its path; W empty although the span points; every word only in owners; the two forms of an escape split between own and W; answers in the output only; a word repeated at other offsets; CJK and pair scripts at cuts; two `Words` parts held in different fields (the start's bits restrict only P); `or` and `not` parents unchanged. N39 rewritten: the start word mutated to a token that the compiled requirements do not have (an escape form IS required), and the requirement construction mutated apart; N22 stays. New planted bugs: a field bit lost in the merge of duplicates; P's bits applied to another part; the union's (or a temporary's) capacity not reserved; the compressed dictionary stream undercharged; a shared cursor reused backwards; a publication after the memo's cancel; a request admission in two steps. Each primitive is instrumented before it runs (an early fallback cannot hide uncharged work), and the inherited gate 4, 4b and D195 planted bugs of every changed helper are planted again. Concurrent answers: every call of a concurrent test keeps and compares its result (the harness fails on an error). F77 has no session-id workload (the session kinds had 0 queries): they are reported as unmeasured on real data, and synthetic fixtures with populated sessions, names, attributes and booleans carry their semantics. D308 unchanged.

*The smaller first build (the review's order).* (1) D301 alone, with a count of how often it refuses before `holds`. (2) D300, bounded: the shared term infos, the one candidate stream, the existing matchers. (3) The lazy trace-id component of D302 only after its proof (T21, T22) holds. (4) The full measure again. (5) The count of duplicate work, which decides D303. (6) The profile of 1 against 4 callers, before any remedy of D305. (7) D304 deferred. This is a smaller experiment with the same targets, not evidence that it reaches them: if both lists are broad, or every word recurs in most histories, the full matcher stays necessary and the stop rule may still fail; D307's product fallback (pieces off by default) stands.

### Gate 5. `contains` and `prefix` with several words

- **Built**: 6.5. The scan search stays the way for these queries until this gate is proved, and stays as the reference after it.
- **Tests**: `INSIDE_KINDS` with pointers against the scan search; `inside_a_word_limit`; `the_limit_counts_all_patterns`; a prefix that must not match; escape variants at one position.
- **Planted bugs**: the patterns are not opened on the stitch fields; the limit is counted for each pattern alone; a pattern that comes twice counts once.
- **Measured (timed)**: the kinds against today's `RegexPhraseQuery` on the seven data sets.
- **Stop rule**: as gate 4.

### Gate 6. Times, memory, and the default

Before the option can be the default, timed with `pieces` on against off, the same build, back to back: the load of all seven data sets and the live scenario; Q1 to Q8, Q12 to Q23 and every kind of gates 4 and 5 on a store; the page of 50 with previews, `get_span`, `get_trace`, `export`; an `upsert` load (a parent, its children, the parent again) in one commit and over several; a restart in the middle of a load, with the bytes of what is then written whole; `bench/import/run.sh` two times; a 10 M span run of `magpie-scale` (`segments`, `delete --user user_0`, `retention`); `magpie-stress bigtrace`; peak memory of each load. **And the bytes**: the size of the store with `pieces` on against off, by bytes of text, for three runs that lose sharing: a restart in the middle of the live scenario, a trace cache so small that traces leave it while they are written, and traces that grow over the cache. No number is promised for them; they are measured before the default is chosen.

**Stop rules**: a load more than 20% slower on `real-wildchat`; a word search more than 1.2 times today's; any search kind more than 3 times today's on real data; peak memory of a load more than 25% up; "segments that cover one moment" above 1.0 on a 10 M store. Each one: the option stays off, and a FINDINGS section says why. Then FINDINGS, PLAN, PRODUCT, MARKET and `architecture.py`.

## 14. Risks, and what comes later

| # | Risk | What would settle it |
|---|---|---|
| 1 | **The bytes.** The estimate of 1.6 for a stitch at every seam: `small` is 0.4 to 0.8 points under today, `real-lmcache` at 0.050 to 0.058 where step 1f had 0.041. The store also has no rule 2 (0.05 to 0.73 points on four other data sets; not measured on `small`), stored previews, and hours that end PLAIN | Gate 3b measures all seven. Its stop rule: not smaller than today on a data set: stop, measure where the bytes are, and let the remedy follow the largest part. A shared stitch cannot win back the bytes of a PLAIN hour |
| 2 | **Sharing that is lost**: an hour with a hard case is PLAIN for good; a trace that goes on after a restart or after it left the cache writes whole texts. Before gate 3c the parent pattern is a hard case | The counts of 4.3 in gates 3b and 3c, with the stop rule |
| 3 | **A phrase next to a filter that picks few spans**: `PiecePhrase` makes the whole answer of a segment first | Gate 4 times it. The text condition last ends it for whole segments |
| 4 | **A count or a sum on the search threads** | One cell for each segment. Gate 4 times it |
| 5 | **The spool with `Durability::None`**: each write is coded and written to a file; the import has that durability as its default; no limit on its disk | Gate 3a times the import |
| 6 | **The writer thread** does the table, the values and a tokenizer pass for each text with a pointer | Gate 3b, the loads; a profile of `real-lmcache` |
| 7 | **A very big hour**: one rebuild writes every document of it, in one commit, on the writer thread; the callers wait when the queue is full. A commit with a large rebuild takes long: the timer starts a commit, it does not end it | Gate 3a: the work count and a rough time of a rebuild of 100,000 spans; kill points inside a rebuild. It happens at most once for an hour |
| 8 | **Rebuilt documents land in the newest segment**: it then covers the time of the rebuilt hour | Gate 3a counts it against plain upserts of old spans, with a stop rule |
| 9 | **A read of one span of a very big trace**: the map of the resolver visits the columns of every document of the trace and hour, for each call | Gate 3b counts it. If `get_span` is more than 2 times today's: keep the map of a trace and hour in the reader, inside the budget of 6.7 |
| 10 | **The bytes of one scan batch** are not bounded by a number: Tantivy's writer has no hard limit of its memory | 6.7, point 5: the rule is one batch at a time for a store; gate 3b-1 measures batches of different kinds and sets the batch size |
| 11 | **The scan search as the way out** of a full budget is very slow, and scans wait for each other | Gate 4 counts how often. If it is ever used on real data: a larger budget, as an option |
| 12 | **The owner by number** where the numbers are not in order: kept texts make that common | Gate 4 counts such segments. Then a short sorted list of only the documents that break the order |
| 13 | **The first phrase after a big merge** pays the reader state | Measure; make it after the reload |
| 14 | **`indexing_threads` above 1**: owner and pointer of one commit in two segments; the documents of a rebuild in two segments | The model test with 4 threads (the review ran the delete of a rebuild with 4 threads: right) |
| 15 | **S3 cold reads** touch more ranges | Count requests on a cold reader on `real-lmcache` |
| 16 | **The stored previews** cost bytes on the data sets with few repeats | Gate 3b counts them (5.3) |
| 17 | **Hash identity**: a wrong text with a chance under 10^-17 for 10^12 full tables, if the assumption of 3.3 holds | Stated |
| 18 | **A store with the mark `wal/DAMAGED`** does not open until an operator acts | By design (3.8). The error and the README of the server say what to do |
| 19 | **Positions are 32 bits.** With a gap of 64 a text needs 67 million gaps to run out | The writer makes no pointer in a text once its positions pass 2^31 |

**Later: not in step 3, each with a design of its own, each measured in the bench first.**

| What | Why not now | What it is worth |
|---|---|---|
| **One stitch for the first seam of a trace and hour** (step 1f) | Another span then needs the stitch: three reviews found holes in its upkeep (a replaced span, a stitch in a segment that owns nothing, a restart) | **Measured** in the bench, for the two rules of step 1f together (F59 against F57): 0.2 to 2.5 points of raw; **estimate** for this rule alone (1.6): 0 to 2.4 points |
| Rule 2 of the cut (a known end piece) | The cut must depend on the text alone while the rules of 3.6 and 3.7 are proved | **Measured** in the first bench step: 0.05 to 0.73 points |
| A table for a trace that comes back into the cache | It needs a read of the trace, or a mark on disk | **OPEN**: gate 6 counts the bytes written whole after a restart |
| The copy rule by cost; one words list for a span | W is the largest cost of a pointer (5.1% of raw on `small`, 6.6% on `heavy`) | **OPEN** |
| A hard case that keeps sharing (a second rebuild with a new deduplication, or a text that keeps the part that is equal) | Version 5 had the first; it needs a table and a count | **OPEN**: gate 3c counts how many hours end PLAIN |

## 15. What is still open

| # | Open | Where it is settled |
|---|---|---|
| 1 | The real bytes of the store with a stitch at every seam, without rule 2, with the gap of 64 and the stored previews | Gate 3b |
| 2 | The cost of the reference and of the coding of a record span by span; the cost of the spool | Gate 3a |
| 3 | The time and the work of a rebuild of 100,000 spans; segments that cover one moment after rebuilds | Gate 3a |
| 4 | How often a write is a hard case, with no kept text and with it; how many hours end PLAIN; what is written whole after a restart and after an eviction | Gates 3b, 3c, 6 |
| 5 | Blocks unpacked and column visits for `get_span`; owner reads of an export | Gate 3b |
| 6 | The bytes of one scan batch (not a part of the rule: 6.7, point 5) | Gate 3b-1 |
| 7 | The cost of the reader state of a merged segment; segments not in order; how often a query is scanned | Gate 4 |
| 8 | A phrase next to a filter; a count on the search threads | Gate 4 |
| 9 | `prefix`, and `contains` with several words: no time is measured anywhere | Gates 4, 5 |
| 10 | The count of a rare word (1.17 to 2.10 times today in the bench, F59) | Gate 4 |
| 11 | S3: requests of a cold reader | Gate 6 |
| 12 | Today's code, not changed by step 3: a replay holds every record that is not committed in memory at once; `uncommitted_bytes` does not count error text, attributes or events; the log has no limit of its size on disk | Not in step 3 |

## 16. Decisions for PLAN.md when this is built

- The three invariants are what "correct" means for pieces (1.5).
- A stitch at every seam, in the span that has the seam; no span depends on the stitch of another. "One stitch for the first seam" (D89) is not in step 3. This changes D89.
- Every piece decision is made on the writer thread when it takes the span, in the order of the log; the document goes to the index at once, with today's delete of an `upsert` (3.2).
- A trace shares only while the writer has known it from its first span; every other trace writes its texts whole (3.4).
- A hard case marks its trace and hour dirty; a dirty hour is rebuilt at the ordinary commit, with its texts whole, and is PLAIN after it; a trace and hour is rebuilt at most once; not known means dirty; no commit is made inside a record (3.7).
- A rebuild copies a committed document field by field as it is stored, and reads the pending spans back from the write log by a reference to one span; with no log, from a spool (3.7, 3.8).
- A rebuilt document is, field for field, the document that today's write path writes for the same span with no cut: the trace number of a pending span is added as `apply` adds it (3.7).
- A record that the running writer finds damaged fails the store and leaves a mark; `open` refuses a store with the mark. `Wal::open` keeps its rule, which is per file (3.8). Every file change of a writer `open` comes after the writer lock.
- A changed text gets fresh numbers; a text that did not change keeps its part of the document; a piece never keeps a number on its own (3.6).
- When the piece numbers run out, the option acts as off, and the counter in the commit moves to 2^56 (3.5).
- Identity of a piece and of a text is a 128-bit hash (with the length for a piece); bytes are compared when they are in memory (3.3).
- The gap is 64 positions; a part with 64 positions or more left out between two words is refused; the size limit stays 4,096 (2.3). This changes D80 and D82.
- A stored preview whenever a pointer starts inside the first 200 characters (5.3).
- One resolver of owners with a byte limit for every read and for the rebuild (5.1).
- The scan search is the reference of the fast search and the way out of a full reader budget; the budget counts what is allocated and what queries hold; the scan runs one batch at a time for a store, outside that count (6.6, 6.7).
- `Options::pieces` is per open and not a part of the format; `next_piece > 0` turns the handling of pieces on (section 9).

## 17. What was run for this document

Scratch tests, debug build, never in a commit. No timed run.

**For version 6**, on the code of `5220396` (`cargo test -p magpiedb --test scratch_v6`; a copy: `/tmp/magpie-v6-scratch/scratch_v6.rs`):

| Test | What it does | Result |
|---|---|---|
| `a_second_open_and_the_log_folder` | A writer holds a store (`Durability::Os`), with and without a record that is not committed. A file `wal/DAMAGED` is put there by hand. Then a second `Store::open` as a writer, and one read-only; the names and sizes of the files of `wal/` before and after | **Passed, and it shows today's order.** The second writer is refused (the lock of the index is busy), but only AFTER `Wal::open` ran: with a record that is not committed it left a new empty log file (`...03.log`) in the folder of the live store; the live record stayed whole (371 bytes). The read-only open touched nothing. No open removed the file put there by hand. So: the check of the mark must be the first thing of `open`, and the cleanup of the spool must come after the writer lock |

This order is fixed in the product since: a store folder has a writer lock that is taken first (`WriterLock`, commit `a3c7f83`; `tests/second_writer.rs`). Version 7 builds on that lock (3.8).

**Counted for version 6** from `results/pieces-1e-<data>.json` and `results/pieces-1f-<data>.json`: the bytes of the stitch fields and the counts of seams and stitches (1.6).

**For version 5** (a copy: `/tmp/magpie-v5-scratch/scratch_v5.rs`): the record of a pending write is in the log file before any commit, whole, masked, with its cost, and gone after the commit; none with `Durability::None`; `upsert(s, hour 1)` then `write(s, hour 0)` leaves 2 documents on the store of today, the other order 1; a run of numbers is a range of the `r_piece` word list. **All passed.**

**For version 4** (a copy: `/tmp/magpie-v4-scratch/scratch_gap.rs`): a phrase and a regex phrase cross a gap only with as many left-out positions as the gap, for 4,096 and for 64; a delete of "the term `trace_id` and `started_at` in one hour" kills the document of the last commit and the one added before it in the same commit, and nothing else. **Both passed.**

**Run by the reviewer of version 5** (`/tmp/magpie-v5-review-scratch/`): the references stay readable over a queued tail, a new log file, a reopen, a `repair` commit and the commit of the replay; `Wal::open` after a changed byte gives no record and no error; a committed span through `from_doc` and `to_doc` changes its cost by one; one pointer run of two owners needs two owner documents; the delete of a rebuild is right with 1 and 4 indexing threads, sorted and not; a word list of 527 bytes on disk is 220,384 bytes as a list.

Not run: any timed benchmark; the product's test suites; anything of gates 3a to 6 (nothing of them is built).

## 18. Sources and limits

- **Measured**: F57 (step 1e: bytes and times with a stitch at every seam), F59 (step 1f), F58, F48, F50 to F52, F54, F56; `results/pieces-1e-TABLES.md`, `results/pieces-1f-TABLES.md`, `results/pieces-1e-<data>.json`, `results/pieces-1f-<data>.json`, `results/pieces-real-TABLES.md` section 7 (rule 2), `results/pieces-1d-TABLES.md`; `docs/PLAN.md` D74 to D89.
- **The reviews**: of versions 3, 4 and 5 (2026-12-01, a second model); their file and line numbers are of `d14c920`, `cecfdc3` and `5220396`.
- **Read in the code**: `crates/core/src/wal.rs` (all); `cut.rs`; `span.rs` (`schema`, `before_pieces`: which fields of a span are stored; `nanos`, `dollars`, `Fields::to_doc`, `number_pieces`, `text`, `text_start`, `from_doc`, `settle_cost`); `store.rs` (`Options`, `CommitInfo`, `PendingTrace`, `Facts`, `FactCache` with `shrink`, `testing`, `Prepared`, `Msg`, `Writer::number`, `apply`, `repair`, `forget`, `drop_old`, `finish_drop`, `finish_spans`, `commit_inner`, `run`, `payload`, `span_sizes`, `new_index_writer`, `whole_hour`, `Store::open` and the place of `Wal::open` in it, `record`, `submit`, `add`, `prepare_spans`, `create_index`); `store/delete.rs`; `trace.rs` (`SpanFact`, `FactColumns`, `committed_facts`); `query.rs` (`search_query`, `get_trace`, `build`, `tokenize`, `time_range`, `trace_texts`, `stored_texts`, `run`); `contains.rs`; `export.rs` (`ParentOf`, `get_span`, `Export::open_segment`, `next_row`, `line`, `chunk`); `tokenizer.rs`; `merge.rs`; `lib.rs` (`internals`); `tests/model.rs` (`tear_log`); `crates/server/src/import.rs`, `crates/server/src/main.rs`; `crates/s3/src/writer.rs` (`gc`), `crates/s3/src/reader.rs`; `bench/magpie/src/main.rs` (`live`, `to_span_v`); `bench/magpie/src/pieces.rs`, `pieces/stay.rs`, `pieces/one.rs`, `pieces/join.rs`.
- **Read in Tantivy 0.27.0**: `src/indexer/index_writer.rs` (`delete_query`, `prepare_commit`); `src/indexer/merger.rs`, `segment_manager.rs`, `segment_updater.rs`; `src/collector/count_collector.rs`; `src/query/weight.rs`; `src/query/phrase_query/regex_phrase_weight.rs`; `src/postings/postings_writer.rs`.
- **Not read again, taken from version 2**: `drop_inner`, `delete_inner`, `rollup::Taken`.
- **Limits.** One machine. Nothing of gates 3a to 6 is built. The bench numbers are from throw-away indexes with 1 to 19 segments, one thread, no deletes, no `upsert`, no merge that changes the order of documents; they have rule 2 and a gap of 4,096. Step 1e (a stitch at every seam) was measured with no copy rule and with each stitch as a value of its own; the store has the copy rule and slots: its bytes are an estimate until gate 3b. The reference into the log, the mark, the spool, the dirty mark, the physical rebuild, the rule of the unchanged text, the resolver, the reservation of the reader budget, `Within` and the search with patterns are from reading and reasoning: no line of them has run.
