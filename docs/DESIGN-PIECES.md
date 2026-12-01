# Design: keep a repeated piece of text once, in the real store (ANU-72). Version 3, for build step 3

**Status: DESIGN of build step 3 (pointers). Nothing of step 3 is built.** Date: 2026-12-01. Base: `main` at `d14c920`. One machine.

| Step | What | Status |
|---|---|---|
| Build step 1 | The file format of schema 10, with nothing in it | **In the store** (F56, D80 to D82) |
| Build step 2 | The cut, every piece own, behind the test switch `testing::CUT_TEXTS` | **In the store** (F58, D84 to D88) |
| Bench step 1e | A stitch at each seam, the phrase search in one pass | **Measured in the bench** (F57, D83) |
| Bench step 1f | One stitch for the first seam of a trace and hour, small repeats stay own text | **Measured in the bench** (`results/pieces-1f-TABLES.md`; no F section yet; its times are rough) |
| Build step 3 | Pointers: this document | DESIGN |

**The old texts** are in git. Version 2: `git show d14c920:docs/DESIGN-PIECES.md`. Version 1: `git show a4f9bf8:docs/DESIGN-PIECES.md`.

A number here is **measured** (a file in `results/` or a FINDINGS section is next to it), an **estimate** (the method is next to it), or **OPEN**. No time was measured for this document. Nothing was run for it: no build, no test. Every claim about the code names the file and the function that was read.

## Read this first: what cannot work in the real store as version 2 or the bench has it

| # | Version 2 or the bench said | What the code says | What version 3 does |
|---|---|---|---|
| 1 | The long-phrase search finds the owner of a piece by a binary search: "in a segment the piece numbers grow with the document number" (`bench/magpie/src/pieces/one.rs`, `Pass::find`; F57) | Not true in a store. (a) A merge puts the documents of its segments one after the other, in the order of the list it gets (Tantivy 0.27 `src/indexer/merger.rs`, `get_doc_id_from_concatenated_data`; `src/indexer/segment_manager.rs`, `start_merge` keeps the order of the ids). Our merge rule gives that list in the order of TIME (`crates/core/src/merge.rs`, `CappedMerges::order`: `order.sort_by_key(\|s\| (s.newest, s.ids[0]))`, used by `compute_merge_candidates`), not in the order of the writes. An import in no time order breaks it. (b) `cluster_by_trace` sorts each segment by trace id (`store.rs`, `create_index`: `sort_by_field`). (c) The upsert rule puts old numbers into a new document | The reader looks at each segment once: are the numbers in order? Yes: the binary search. No: it finds an owner among the spans of the trace (6.7). No code may assume the order |
| 2 | Step 1f: one stitch for a seam, in the FIRST span that has it. The two pieces of a stitch are read from the recipe of that span (`one.rs`, `Pass::pair`). The set "seams that have a stitch" is in memory only (`pieces.rs`, `TraceTable::stitched`) | A store has `upsert`. The first span can be replaced, or can lose the seam. Then no document has the stitch, and a later span with the seam is not found: a wrong answer. After a restart nothing says which seams have a stitch | Invariant I3 (1.5). A column says which seams of a span have a stitch (`s_in`, `s_out`). A span that owns the second piece of a seam always makes the stitch. The hard upsert hands a stitch on (4.3) |
| 3 | The own pieces of a span have numbers that follow each other (`stay.rs`, `Table::num`: `first + j`; `one.rs`, `ShortWeight::names` looks for one run `lo ..= hi`) | With the upsert rule a new version owns old numbers and new numbers | Own numbers are runs (`p_in`, `p_out`, in the store since step 2). Two pieces are "glued" only when their numbers follow each other AND they are next to each other in the own text of one span. Every other neighbour pair is a seam (1.5) |
| 4 | The reader state is made once for the whole index. One part (`Ctx::pointed_owner`: "this span brings a piece that a span of ANY segment points to", `join.rs`, `Ctx::new`) depends on other segments | A store gets a new segment every 500 ms. A bit of an old segment would change at each commit | The reader state of a segment is made from that segment alone, once. `pointed_owner` is not built (6.7) |
| 5 | Version 2, 3.2: rule 2 of the cut runs on the writer thread, "only those pieces are hashed again" | The writer thread has no words of the text. A cut needs them (`cut.rs`, `Cutter::piece_end` takes `Places`). Rule 2 there means a second tokenizer pass, or the words of every text in the queue | The whole cut runs on the caller's thread. Rule 2 is not in the first build (3.2, open decision B) |
| 6 | Version 2, 4.3: the adopter "is written again, cut with: own these numbers" | A second cut of the same text need not give the same pieces: rule 2 depends on what the trace had before, and a later build can have other cut rules. Then the adopter does not have the lost piece as a piece | An adopter is built from its RECIPE, with no cut (4.3) |
| 7 | Version 2, 4.2 and 4.3: the upsert rule and adoption keep "every pointer has an owner" | Written before the stitches. An upsert can also break a glued pair or remove the only stitch of a seam | The hard upsert has three kinds of need: a lost piece, a lost stitch, a pair that is no longer glued (4.3) |
| 8 | Version 2, 5.2: the export keeps a segment open "until the export has passed the last hour it covers" | Not enough. An owner can START later than a span that points to it (same hour, written earlier). `Export::next_row` (`export.rs`) opens a segment only when the export gets to its earliest start | Owners are looked for in every segment that covers the hour, open or not yet open (5.2) |
| 9 | Version 2, step order: "pointers first, the search later" | A store with pointers and today's search gives wrong answers. Each small step must leave the store correct with the switch on | Step 3a has an exact, slow search that reads the texts (6.6). It stays as the reference of the fast search |
| 10 | The bench times a phrase alone | `PhraseWeight::scorer` (`one.rs`) makes the whole answer of a segment before the collector sees one span, and holds one lock for the search (`shared: Mutex<Shared>`). A phrase next to a filter that picks few spans, and a count on the search threads (`Store::run`, `query.rs`), are not measured | Risk 2 and 3 (section 14). The text condition goes LAST in the AND (6.1) |

Step 2's code already says two of its parts must change (F58, "What did not hold in the design", points 2 and 3): `Fields::to_doc` makes the values of a cut text on the caller's thread (`store.rs`, `prepare_spans`), and `Writer::apply` gives an `upsert` new piece numbers (`Fields::number_pieces`).

## Summary

1. A text of 256 bytes or more is cut into pieces of about 1 KB. A new piece stays in its span, stored and indexed as today. A piece that an earlier span of the same trace and hour holds is a pointer. There are no piece documents. (Kept from version 2.)
2. **Three invariants** say what a correct store is (1.5): every pointer has one live owner (I1), the words list is exact (I2), every seam has a live stitch or is a glued pair (I3). The model test checks them from a test-only list of the index. Correctness never depends on the table in memory.
3. **Schema 11**: schema 10, plus the stitches (`x_in`, `x_out`), which seams have one (`s_in`, `s_out`), and two fields kept empty for previews (`pv_in`, `pv_out`). A text with no pointer has no recipe column. The gap between two runs becomes 64 positions, with a new rule for the query (open decision C).
4. **Threads.** The caller's thread cuts and hashes. The writer thread asks the table, makes the values, the words list and the stitches. The order of the write queue is the order of all table decisions.
5. **Upsert.** The new version owns its old pieces again, with the same numbers, found by hash. What the old version gave to other spans and the new one does not give is a **hard upsert**: a commit first, then one span that needs it is written again from its recipe (adoption). Step 3a builds a simpler, slower hard upsert first.
6. **Reads.** `get_trace` reads no other document. `get_span`, `export` and a long preview read the owners: found among the spans of the trace, read in doc store order, only the values needed.
7. **Search.** One word: four lists and the count of step 1f. A phrase: one Tantivy `Query` (own text, lists of pieces, stitches). `contains` with one piece: `Inside` of step 1f. With several pieces: the same phrase search with a set of words at each place (step 3d).
8. **Reader state**: per segment, made once from that segment, when a text query first needs it, with a limit. Nothing is kept up at a commit.
9. **The switch**: `Options::pieces`, per open, not a part of the format. The environment variable goes away.
10. **Build**: five small steps (3a to 3e). Each leaves the store correct with the switch on.

**The three biggest risks.** (1) The hard upsert is rare and has many parts; a miss is a silent wrong answer. (2) A phrase next to a filter that picks few spans can cost more than today. (3) More work on the writer thread: a load can get slower.

---

## 0. Words used

- **Piece**: a part of a long text, about 1 KB. **Own piece**: its text is in this span's document. **Pointer**: a piece of this span's text that another span's document holds. **Owner**: the span whose document holds the piece.
- **Recipe**: the numbers of all pieces of one text, in order.
- **Run**: numbers that follow each other. One column value (`cut::runs`, `cut::run_of`).
- **Glued pair**: two pieces whose numbers follow each other (n, n+1) and that are next to each other in the own text of one span. A phrase over them is in that span's own text.
- **Seam**: two pieces that follow each other in a recipe and are not a glued pair.
- **Stitch**: the words of the 8 positions before a seam and the 8 after it, with positions, not stored.
- **Table**: the writer's memory of one trace: hash of a piece to its number.
- **Hour** of a span: `started_at` divided by 3,600,000 (`HOUR_MS`).
- **W**: the words fields `w_in`, `w_out`.
- **Hard upsert**: an `upsert` whose old version gave something to other spans that the new version does not give.

## 1. The shape

### 1.1 In plain words

- A text under 256 bytes stays whole, as today.
- A longer text is cut (1.3). The writer asks the table of the trace: is this piece known in this hour?
  - No: the piece is **own**. Its text goes into `input` or `output` of this span.
  - Yes: the piece is a **pointer**. The span keeps the number (in the recipe, and as a term `r_piece`). The words of its pointer pieces that its own text of that field does not have go into W, with no positions.
- **The copy rule** (step 1f): a run of repeated pieces under 512 bytes, in a text that has other pieces too, stays own text. Each such piece gets a new number. The table keeps the first owner.
- Own pieces that are next to each other in the text have positions that follow each other. Between two runs of own pieces is a gap (an empty value), so a phrase never matches across text that is not there.
- At a seam the span keeps a stitch, when no span of the trace and hour has one for these two pieces, or when the span owns the second piece (1.5).
- The bytes at the end of a text that hold no word (at most 256) are kept apart (`r_in_end`, `r_out_end`).

### 1.2 Example: three spans of one trace, one hour

A to G are pieces of about 1 KB. Numbers in brackets.

| Write | Text | What the document gets |
|---|---|---|
| S1, the root, `upsert` at its start | input = A B C | `input`: 3 values. `p_in`: run 1..3. `o_in`: 3 values. No `r_in` (no pointer). No stitch: (1,2) and (2,3) are glued |
| S2, a model call | input = A B C D, output = E | `input`: 1 value D [4]. `p_in`: 4. `r_in`: run 1..4. `r_piece`: 1, 2, 3. `w_in`: the words of A, B, C that D does not have. Seam (3,4): S2 owns 4, so a stitch in `x_in`, and `s_in` = 3 (the place of D in the recipe). `output`: E [5], `p_out`: 5 |
| S3, a model call | input = A B C D E F | `input`: 1 value F [6]. `r_in`: run 1..6. `r_piece`: 1..5. Seams: (3,4) has a stitch in S2: none here. (4,5): 4 is the last piece of S2's input, 5 the first of its output: not glued, no stitch yet: a stitch here. (5,6): S3 owns 6: a stitch here. `s_in`: 4, 5 |
| S1 again, `upsert` at its end | input = A B C, output = G | The old document goes. The new one owns 1, 2, 3 again (**the same numbers**), and G [7]. S2 and S3 are not touched |

A phrase of 5 words over the end of C and the start of D is found in the stitch of S2. S2 is an answer. S3 is found by the list `r_piece = 4` and its recipe (3 right before 4).

### 1.3 The cut (code: `crates/core/src/cut.rs`, `Cutter`; in the store since step 2)

1. **End bytes.** The bytes after the last word, at most 256, are taken off (`words_end`).
2. **A known end piece first.** NOT in the store. In the bench only (`bench/magpie/src/pieces.rs`, `Cutter::cut`, `TraceTable::tails`). Open decision B.
3. **Cut by content.** A gear hash; from 256 bytes on, a cut where the top 10 bits are zero; forced at 8,192 bytes (`piece_end`).
4. **Move the cut forward to a safe border** where the piece has 8 positions or more.

- **C1** (the words and positions of a text are those of its pieces) and **C2** (a middle piece has 8 positions or more): measured on 2,169,737 spans (`results/pieces-1d-TABLES.md` section 7), tested in `cut.rs` (`the_pieces_have_the_words_of_the_text`).
- Without rule 2 the cut of a text depends on the text alone. This design needs that in one place: the upsert rule finds an old piece again by its hash (4.2).
- **What rule 2 is worth, measured** in the first bench step, where a piece was a document (`results/pieces-real-TABLES.md`, section 7, rows `no-known-end`): 0.73 points of raw on `heavy`, 0.40 on `real-lmcache`, 0.47 on the full history, 0.05 on `real-swe-smith`. The numbers of step 1f below are WITH rule 2. A store without it is larger than these numbers by about that much: **estimate** (other index shape), to measure in step 3a.
- A change of the cut rules in a later build does not make an old store unreadable: a recipe holds numbers. It makes the upsert rule miss for a span that the old rules cut (a hard upsert, correct and slow). Say so in `agent-pieces.md` when `cut.rs` changes.

### 1.4 The scope: one trace and one hour (kept)

- A span points only to a piece of its own trace, owned by a span that starts in the same hour.
- Why the hour: `drop_before` removes every span before a whole hour (`whole_hour`, `Writer::finish_drop` in `store.rs`: one delete of `started_at < cutoff`). Owner and pointers are on the same side of every cutoff.
- Why the trace: a delete for privacy removes whole traces (D46, `store/delete.rs`: `ByNum`).
- In the code the hour is a part of the hash of a piece (3.3). A span of another hour can never find the piece.

### 1.5 The three invariants

After every commit, for every live span E:

- **I1, pieces.** Each number in a recipe of E has exactly one live document that owns it. That document is of E's trace and starts in E's hour.
- **I2, words.** For each text field of E: W holds exactly the words of E's pointer pieces of that field that E's own text of that field does not have.
- **I3, seams.** For each two pieces (x, y) that follow each other in a recipe of E: they are a glued pair in a live document, or a live document of the trace has a stitch for (x, y). And: a span that has a seam (x, y) and owns y has the stitch itself.

Why the last sentence: the search finds the spans of a seam by the list `r_piece = y`. A span that owns y is not in that list. It is found by its own stitch. So the search needs no look-up "who owns y" for a phrase of 9 positions or fewer.

A stitch or a piece in a DEAD document (an old version) still says the truth: a number names the same bytes for ever (D81: a number is never used again; the upsert rule gives an old number only to the same bytes). The search may use it. It must never need it: a merge removes it.

### 1.6 The bytes (measured in the bench, step 1f; store / raw, zstd 9, 1 MB blocks)

| Data set | Today | 1d | 1e | 1f | Stitches, % of raw | W, % of raw |
|---|---|---|---|---|---|---|
| `heavy` | 0.423 | 0.242 | 0.253 | 0.246 | 0.39 | 6.57 |
| `small` | 0.440 | 0.413 | 0.445 | 0.420 | 1.45 | 5.10 |
| `real-swe-smith` | 0.330 | 0.289 | 0.295 | 0.292 | 0.42 | 1.51 |
| `real-wildchat` | 0.591 | 0.577 | 0.581 | 0.578 | 0.18 | 2.05 |
| `real-lmcache-new` | 0.372 | 0.340 | 0.345 | 0.343 | 0.40 | 1.51 |
| `real-lmcache` | 0.268 | 0.041 | 0.051 | 0.041 | 0.10 | 1.27 |
| full history | 0.247 | 0.050 | 0.066 | 0.051 | 0.14 | 1.60 |

Source: `results/pieces-1f-TABLES.md`, section 1. Throw-away indexes, not a store. The rule: a stitch of 8 positions for the first seam, a run under 512 bytes stays own. W is span lists almost only: about 1 byte for each (span, word) entry (**counted** for this document: `w_in` span-list bytes over `words_in_the_words_fields` in `results/pieces-1f-<data>.json`: 1.10 on `heavy`, 1.55 on `small`, 0.66 on `real-lmcache`).

**The store will differ from this table** in four known ways: no rule 2 at first (larger, 1.3); `s_in` / `s_out` (larger, 2.1); no recipe for a text with no pointer (smaller, 2.2); the gap of 64 (smaller, open decision C). The real sizes are the first result of step 3a.

## 2. The schema of step 3: schema 11

`SCHEMA_VERSION` 11 (`crates/core/src/span.rs`). Both indexes have one schema; the traces index never fills these fields.

### 2.1 The fields of pieces

| Field | Since | Tantivy options | Value |
|---|---|---|---|
| `p_in`, `p_out` | 10 | `u64`, `FAST` | The numbers of the span's OWN pieces of this text, in the order of the text, as runs (`first << 8 \| count - 1`). A run ends where the numbers do not follow each other. It does not end at a gap |
| `o_in`, `o_out` | 10 | `u64`, `FAST` | For each own piece: `end position << 1 \| gap`. Gap: pointer pieces come between it and the next own piece |
| `r_in`, `r_out` | 10 | `u64`, `FAST` | The recipe, as runs. **Only when the text has a pointer** (2.2) |
| `r_in_end`, `r_out_end` | 10 | text, `STORED` | The end bytes |
| `r_piece` | 10 | `u64`, `set_indexed()` (terms only) | One term for each pointer piece, once. Also for a piece that the span owns and has a second time in a text |
| `w_in`, `w_out` | 10 | text, `Basic`, tokenizer `whitespace`, not stored | W: I2 |
| `x_in`, `x_out` | **11** | text, `WithFreqsAndPositions`, no fieldnorms, not stored, tokenizer `raw` (never used: every value is given as tokens, `add_pre_tokenized_text`) | The stitches of the text, as ONE value. Stitch number j has the positions `j * 32 .. j * 32 + 31` (a slot). The first word after the seam is at `j * 32 + 16`. A word is the word of the plain analyzer |
| `s_in`, `s_out` | **11** | `u64`, `FAST` | For each stitch, in the order of the slots: the place in the recipe (from 0) of the piece AFTER the seam |
| `pv_in`, `pv_out` | **11** | text, `STORED` | Kept empty. For the first 200 characters of a text that starts with a pointer, if the count of 5.3 says so (open decision D) |

- The value j (not empty) of `input` is the own piece j: number j of `p_in`, value j of `o_in`. An empty value of `input` is a gap.
- **A pointer in the three old columns:** it is in `r_in` and in `r_piece` only. It is not in `p_in`, has no value in `o_in` and no value in `input`. The own piece before a run of pointers has the gap bit.
- `s_in` is new against the bench, which took the slot from the place of the seam (`stay.rs`, `Kept::new`: slot `n - 1 - i`). Why a column: after a restart the writer must know which seams an old version had a stitch for (4.4), and a reader must not walk a slot to learn it. The slots are then dense, so the positions in `x_in` are small. Cost: **estimate** 1 to 2 bytes for each stitch (small numbers, bit-packed by the column), so at most 0.05% of raw on `small` (254,570 stitches of 1.13 GB, `results/pieces-1f-small.json`). To measure in step 3a with `disk::parts`.
- A stitch is made only when a word is inside it. A seam with no word in the 8 positions on both sides needs none: no phrase of 9 positions or fewer has a word on both sides.
- **The size of a stitch is 8 positions** (the default of `bench/magpie/pieces1f.sh`). With 8, a phrase of 9 positions or fewer over a seam is whole inside the stitch, and the search needs no owner. The timed bench run can still choose a smaller size. A smaller size needs the owner of a piece by its number in the short search too (6.7): decide it with that cost in the table.
- That a value given as tokens keeps its positions is tested in the bench (`stay.rs`, test `the_slots_of_stitches`), on a throw-away index. To test again on a store in step 3a.
- `meta.json` and each S3 manifest grow by 6 fields: **estimate** 1.4 KB (2.6 KB for the 11 fields of schema 10, version 2).

### 2.2 A text with no pointer has no recipe

In step 2 every text of 256 bytes or more has `p_in`, `o_in` and `r_in`, and `r_in` is `p_in` again (`Fields::number_pieces`). 70% of the cut texts of `small` are one piece, and the three columns cost 0.69 points there (F58).

**Rule: `r_in` is written only when the text has a pointer.** A reader takes the own numbers as the recipe when `r_in` is empty.
- Saves one of the three columns for every text with no pointer. **Estimate**: about a third of the 0.69 points on `small` (`r_in` and `p_in` have the same values there). To measure in step 3a.
- "The text has a pointer" is then one look at the column, where the bench counts the pieces of two columns (`one.rs`, `Pass::has_pointer`).
- `p_in` and `o_in` stay: a later span can point to the piece, and the search needs the positions of each piece.

Not done now: a text of one piece that stays plain at its first sight and gets a number only at its second (the bench's "inline" texts, `TraceTable::seen`). It saves two more columns for a text that never repeats and stores a text that does repeat twice. **OPEN**: measure in the bench first.

### 2.3 The gap

Today an empty value is 4,096 positions (`tokenizer::GAP`, D80), and a phrase of 4,096 positions or more is refused (D82, `query.rs`, `MAX_PHRASE_POSITIONS`). Every word after a gap has a large position. **Measured** (`results/pieces-1f-TABLES.md`, section 6): the gap costs 0.56 points of raw on `real-swe-smith` (0.2921 with 4,096, 0.2865 with 64) and 0.04 on `heavy`. Open decision C proposes 64 positions. No store has a gap today (`Fields::to_doc` never adds an empty value), so schema 11 is the moment to change it.

### 2.4 Old stores, and what does not change

- A store of schema 10 is refused at `open` (`check_schema`, `payload_seq` in `store.rs`). The way up: `export` with the old build, `magpie-server import` with the new one (D45, D53). A store of step 2 made with the test switch goes the same way.
- `error`, `attributes`, `events`: not cut. No new document type: the span index holds spans only. So `AllQuery` in `Store::build`, `Store::span_count`, `rollup::Taken`, the counts of `drop_inner` and `delete_inner` stay right.
- The commit payload (`CommitInfo`: `next_piece`) does not change.

## 3. The write path

### 3.1 `Store::add`: no change

`Store::add` (`store.rs`): `normalize`, `settle_cost`, the mask (`Mask::span`), the log record (`self.record`), then `prepare_spans`. The cut and the hash see masked text only. D77 holds with no new code.

### 3.2 The threads

| Where | Today (step 2 with the test switch) | Step 3 with `pieces` on |
|---|---|---|
| Caller's thread, `prepare_spans`, `Fields::to_doc` | validate, `SpanFact::of`, the cut, the values of `input` / `output`, `o_in`, the end bytes | validate, `SpanFact::of`, the cut (one tokenizer pass), a hash of each piece. `to_doc` leaves a cut text OUT of the document. Sent to the writer for each cut text: the text, and for each piece its end byte, its end position and its hash (24 bytes) |
| Writer thread, `Writer::apply` | the trace number, the piece numbers, the delete of an `upsert`, `add_document` | Also: the table look-up of each piece, the copy rule, the values of `input` / `output`, `p`, `o`, `r`, `r_piece`, the end bytes; and for a text with a pointer one tokenizer pass (the plain analyzer) for W and the stitches |
| Tantivy's indexing thread | tokenizes all text | tokenizes own text and W. The stitches come as tokens |

- **The order.** `prepare_spans` runs before `submit` takes the log's lock (`Store::add`): two callers can prepare in any order. So nothing on the caller's thread may depend on another span. Every decision that does (own or pointer, a number, a stitch) is made on the writer thread, in the order of the queue, which is the order of the log (`Store::submit`). A replay makes the same decisions in the same order.
- **Two writes of one span in one commit.** The first version is in `PendingTrace::facts`. The second takes it out by span id (`Facts::take`, in `apply` today) and gets what it owned from there. Tantivy applies the delete to every document with a lower operation number, so the first document never shows.
- A text with no pointer costs the writer thread no tokenizer pass.
- The texts come after the other fields in the stored document (the writer adds them last). `ParentOf` (`export.rs`) stops at the parent id, which `to_doc` adds first: no change. Every other reader takes a field by its name.
- With the option off and a store that never made a piece (`next_piece` is 0), `prepare_spans` and `apply` run today's code.
- **Risk, not measured**: the writer thread is one thread (section 14, risk 4).

### 3.3 The hash

128 bits: two SipHash values of the standard library (`RandomState`), with keys made at `open`. The input is the hour of the span, then the bytes of the piece. In memory only: the keys are not stored, and nobody who sends text knows them. The caller's thread has the keys (they never change after `open`) and the hour (`started_at` of the span).

64 bits are not enough: two different pieces with one hash give a wrong text. With 65,536 pieces in a trace and hour and 10^9 traces that is about 0.1 wrong texts (**estimate**: n² / 2^65 for each trace).

### 3.4 The table

In `Facts` (`store.rs`), next to the spans of the trace: `pieces: Option<Box<Pieces>>`.

| Part | What it holds | Bytes |
|---|---|---|
| `list` | For each known piece: hash (16), number (8), hour (4), flags (1). Sorted by number: a new piece always has the largest number, so a push keeps the order | 32 |
| `by_hash` | A hash table of places in `list` (as `Big::places` does for span ids) | about 6 |
| `stitched` | The seams that have a stitch in a span that is live after the next commit: (x, y) to one flag | about 30 for each stitch |
| On `SpanFact` | One pointer more. Behind it, only for a span that has them: the runs of its own numbers, and the seams it has the stitch for | 8 for each span; 8 for each run, 16 for each stitch |

All byte numbers: **estimates** from the structs. To measure with a test like `cache_memory` (`store.rs`).

Flags of a piece: POINTED (another write took it as a pointer since the entry was made), GLUED (this piece and the next number are a glued pair), FROM_INDEX (the entry was read back from the index: its other flags are not known), FREE (only inside one `apply`: its owner is being replaced). Flag of a stitch: AGAIN (a later span has the same seam and made no stitch).

Why no owner id in an entry: the upsert rule goes from the span to its pieces (the runs on its `SpanFact`), then to the entries by number (a binary search in `list`). So an `upsert` in a big trace costs work for the pieces of that span, not for the trace (ANU-64).

**The one rule of the table: every entry names a piece whose owner is live after the next commit, and every stitch entry names a stitch that is live after the next commit.** An entry that is missing costs space, never an answer. An entry that is wrong makes a pointer to nothing.

| Event | Code read | What happens to the table |
|---|---|---|
| First write to a trace in a commit | `Writer::apply`; the cached facts are taken only in `commit_inner` (`self.cache.take`) | **New:** `apply` moves the table from the cached `Facts` into the `PendingTrace` |
| Commit | `commit_inner`: `self.cache.put(trace_id, facts, num)` | The table goes back with the facts. Then the limits of section 11 |
| `upsert` of a span | `apply` | Section 4 |
| `delete_trace` | `apply`, `Prepared::DeleteTrace`: a new `PendingTrace { reset: true }` | The pending table goes with the old `PendingTrace`. **New:** after a reset, the table of the cache is not taken |
| `delete_traces` | `delete.rs`: `self.cache.forget_nums` | Goes with the facts. No change |
| `drop_before` | `drop_inner`: `self.cache.forget_before(cutoff)` | Goes with the facts of every trace that starts before the cutoff. No change |
| A commit fails | `Writer::forget` | The whole cache goes. No change |
| A trace leaves the cache | `FactCache::shrink` | Its table goes with it |
| `open`, `repair`, replay | | Tables are empty |

### 3.5 One span, on the writer thread

For each text that was cut, in the order input then output:

1. For each piece, by its hash: the entry is FREE: **own again**, the old number (4.2). An entry that is not FREE: a **pointer**, and the entry gets POINTED. No entry: **new**.
2. The copy rule: a run of pointers under 512 bytes, in a text that has other pieces, becomes own. A second time of one piece in one span is a pointer (to the span itself).
3. Numbers: the new pieces and the copies of the span get numbers that follow each other, from `Writer::next_piece`, the input first. New pieces go into the table (copies do not: the first owner stays).
4. The values of the text field, `p`, `o`, the end bytes; `r` and `r_piece` when the text has a pointer.
5. For a text with a pointer: one tokenizer pass. W (I2). The seams and the stitches (I3): a neighbour pair (x, y) of the recipe is glued when both are own here, next to each other, and y is x + 1 (then x gets GLUED). Else it is a seam. A stitch is made here when y is own here, or when `stitched` does not have (x, y). Else the entry gets AGAIN.
6. `add_document`.

With `pieces` off: a new span is not cut. Only an `upsert` whose old version owns a piece or has a stitch goes through these steps, and then no piece becomes a pointer (4.5).

### 3.6 A miss: the table does not know

When: after `open`; a trace that left the cache; a trace with more spans than `trace_cache_spans`; a table over its limit.

- **A new span** (`write`, or an `upsert` of a span that is surely new: today's test in `apply`, `again \|\| in_index`): cut against the table as it is. A piece it does not know is new. Costs space, never a wrong text.
- **An `upsert` of a span that the index may hold**: section 4.4.
- The table is not built again from the whole trace. Every entry of a part table is true.
- What a miss costs: one full text stored once more for each trace that goes on after a restart; the next span finds those pieces. **OPEN**: the bytes (section 13, step 4).

### 3.7 The write log, commits, `next_piece`: kept from version 2

- A log record holds the whole span (`wal.rs`, `Op::Spans`). Nothing about pieces is in the log or in the traces index. `Undo`, `repair`, `finish_drop`, `finish_delete`, `finish_spans` get no new case.
- Owner, pointers, stitches, the delete of an old version and an adoption are in the span index. One store commit is one Tantivy commit of it: all there or all not there.

### 3.8 The byte counts

| Count | With pieces | Why |
|---|---|---|
| Queue (`prepare_spans`: text + error + 4,096) | plus 24 bytes for each piece | The queued write holds the whole text |
| `uncommitted_bytes` (`apply`) | own text + W + stitch words + `FACT_BYTES` + previews | Only that goes to Tantivy. With the full text a load of history-heavy traces would commit 15 to 18 times too often (**estimate**, version 2: 93.6% and 94.5% of their text is pointers; the same error as F21, D22) |
| `Writer::text_bytes` (the merge limit, D42) | the full text, no change | A segment is finished at the same number of spans as today. To check: `magpie-scale segments` on 10 M spans |

### 3.9 Merges

- A recipe holds numbers of the store, never document numbers. A merge changes nothing that a recipe says. A merge keeps the order of the values of a number column (F48; `bench/magpie/src/pieces/index.rs`, test `a_merge_keeps_the_order_of_values`).
- Owner and pointer can be in two segments, for ever.
- `CappedMerges` (`merge.rs`) needs to know nothing: all documents are spans.
- A merge does NOT keep piece numbers in the order of the documents (row 1 of the first table).

## 4. Upsert, delete, drop, purge, big traces, the import

### 4.1 What an old version gives to other spans

Three things, and each can be lost:

| What | Who needs it | Lost when the new version |
|---|---|---|
| An own piece n | every span with n in a recipe (I1) | does not have these bytes as a piece, or starts in another hour |
| A stitch for (x, y) | every span with the seam (x, y) and no stitch (I3) | does not have x right before y |
| A glued pair (n, n+1) | every span with n right before n+1 in a recipe (I3) | does not have the two next to each other in its own text |

### 4.2 The upsert rule (rule C of version 2, checked against step 2's code)

Step 2 gives an `upsert` new numbers (`store.rs`, `Writer::apply`: "An upsert gives new numbers too"). That is right only while nothing points. Step 3 replaces it:

1. **What the old version has**: its own numbers and the seams it has the stitch for. Every live copy counts (`write` can store one span id twice; an `upsert` deletes all copies). From the `SpanFact` of each copy: the ones written since the last commit (`p.facts.take`) and the ones in the cache. Else from the index (4.4).
2. If the new version starts in **another hour**: nothing can be owned again. Everything of step 1 is lost.
3. Else: the entries of the old own pieces get FREE. The old stitches leave `stitched` (the AGAIN flag is kept aside). The old GLUED flags are kept aside and cleared.
4. The new version goes through 3.5. A piece with a FREE entry is own again, **with its old number**. A seam the old version had the stitch for, and the new version still has, gets its stitch again (it is not in `stitched`).
5. **What is lost**:
   - an entry that is still FREE. Not POINTED and not FROM_INDEX: nothing points to it; the entry goes. Else: a need;
   - an old stitch for a seam the new version does not have. Not AGAIN, and the table knew the seam since it was made: no other span has it. Else: a need;
   - a pair that was GLUED and is not now, when both pieces are POINTED or not known: a need.
6. No need: the delete of the old copies and the add of the new document, as today. **This is the common case**: a span written at its start and again at its end has the same input. No read, no other document.
7. A need: the hard upsert (4.3), then the new version.

A pointer is only ever made from a table entry, and an entry never goes in the middle of a commit (section 11). So "not POINTED, and in the table since it was made" is a proof that nothing points.

### 4.3 The hard upsert

1. **Commit first**, if the trace has spans that are not committed: a span written in this commit cannot be read back (it is in Tantivy's buffer), and a term query does not see it. The commit is safe in the middle of a batch: only `upsert` batches come here (`Prepared::Spans { replace: true }`), the commit keeps the log record of the batch (`commit_inner` takes `self.applied_seq`, which `run` sets after `apply` returns), and a batch of upserts applied two times gives the same store. `commit_inner` takes `self.pending`: `apply` must number the traces of the rest of the batch again (`Writer::number`).
2. **Look in the index** (the searcher of the last commit, on the writer thread: `Writer::view`, `Writer::reader`). For a lost piece n: the live documents with the term `r_piece = n`, without the copies of the span. For a pair (x, y): the live documents with `r_piece = y`, and the owner of y, whose recipe has x right before y. None: the need is gone.
3. **Pick the adopter**: the span that covers most needs. Read it whole: its stored document and its owners (section 5; the old version of the span is still live in the last commit).
4. **Write the adopter again, from its recipe** (new: `Writer::adopt`). The same span, the same recipe, no cut. The lost pieces it has become its own pieces, **with their old numbers**; their bytes come from the old owner. Then steps 4 to 6 of 3.5: W and the stitches are made again, so it gets a stitch for each seam that has none. Its other fields go through `from_doc` and `to_doc`, with the exact costs as the export writes them (`Export::line`). Its facts are the same: the summary and the saved sums do not move. For the table the adopter is an `upsert` of itself with the same recipe: its own pieces and its stitches are taken and given again, by number, so it loses nothing.
5. Repeat 3 and 4 until no need is left. Each round ends one need or more.
6. Then the new version (4.2, step 6).

The adopter and the new version are written inside one `apply`. No commit can come between them: the writer thread commits between two messages, or in step 1.

**The worst case, counted from the rule:**

| What | At most |
|---|---|
| Commits forced | 1 for each hard upsert |
| Documents written again | the smaller of: the needs, the spans that have a need. One, when one span has all lost pieces (a model call with the whole history) |
| Stored documents read | for each adopter: itself and its owners. **Measured** in the bench, step 1d (`results/pieces-1d-TABLES.md` section 4): median 0 to 2 other documents, 99th percentile 1 to 19, and 65 and 90 on the two data sets with whole histories |
| Work for one adopter | about one write of that span: a tokenizer pass over its whole text for W |
| Over the life of a store | a piece changes its owner only when its owner is replaced. So the adoptions are at most the upserts that lose a piece times the spans that need it; one big span that points to many small owners is written again once for each such owner that is replaced and loses its piece |

Counted in the store: `testing::WORK` gets "hard upserts", "commits forced by an upsert", "adopters written", "stored spans read for an upsert".

**Step 3a builds a simpler hard upsert** (section 13): commit, then every span of the trace in that hour is written again with every piece own, and the trace makes no pointer in that hour while its table lives. It is the shape of step 2, which is proven. Its ceiling: one hard upsert writes the whole trace and hour again. Step 3c puts adoption in its place.

### 4.4 The old version from the index

For an `upsert` of a span that the index may hold, when the memory does not have the old version. A store that never made a piece (`next_piece` is 0) skips all of this.

1. The live copies: the terms `trace_id` and `span_id`, on the searcher of the last commit (the two terms of today's delete).
2. From the columns: `started_at`, `p_in`, `p_out`, `s_in`, `s_out`, `r_in`, `r_out`. No own piece and no stitch: done.
3. Own pieces: read the stored document of the copy. Each own piece is one stored value: hash it. The entries go into the table with FROM_INDEX.
4. Stitches: the pairs are the recipe at the places that `s_in` names. They count as AGAIN.
5. Go on with 4.2.

The pointer pieces of the old version are not read. So after a miss the new version can store a piece as own that the old version pointed to: space, not an answer. An import that runs again over a store in time order does not lose that space: the owner of a piece is replaced before the spans that point to it, and its pieces are then in the table. **OPEN**: measure with `bench/import/run.sh` two times on one store (open decision G).

### 4.5 Every case

| Case | What is written | What stays true |
|---|---|---|
| Owner replaced, the same text | The old document deleted, the new one added, the same numbers, the same stitches | I1 to I3. No other span is touched |
| Owner replaced, a piece lost, nothing points to it | The same; the table entry goes | Its bytes leave the files with the next merge of that segment, or with a purge |
| Owner replaced, a piece lost, a span points to it | Hard upsert | The number stays. Its owner is the adopter |
| Owner replaced, the new version starts in another hour | Hard upsert for every old piece and stitch that a span needs. The new version is cut in its new hour | Owner and pointers have one hour |
| The span with the stitch replaced, the seam is still in it | The stitch is made again | I3 |
| The span with the stitch replaced, the seam is gone, another span has it | Hard upsert: a span with the seam is written again and makes the stitch | I3 |
| A glued pair broken (the new version has the two pieces apart, or one of them) | Hard upsert when a span can have the pair | The pair is a seam now, with a stitch |
| A pointer span replaced | The old document deleted, the new one added, cut again | Its owner may have no pointer now. Harmless |
| `delete_trace` in a normal commit | `delete_term(trace_id)`; the table is made new | Owner, pointers and stitches go together. A span written after it starts the trace again |
| `delete_traces` (D46) | The commit before it, then `ByNum` | Whole traces. No code change. `finish_delete` after a crash: the same |
| A drop by hour that cuts a trace in two (D40) | `started_at < cutoff` | A span of the later hour never points into the earlier hour, and its stitches are its own hour's |
| A span written twice with `write` | Two documents. The second finds the first's pieces: pointers | A later `upsert` replaces both: step 1 of 4.2 takes both |
| A span written twice in one commit with `upsert` | The second takes the first's facts and owns its pieces again | The first document never shows |
| A crash between the two commits | `repair` takes the traces commit back | The span index alone holds the pieces |
| A crash in the forced commit, or after it | The log still has the batch: it is applied again as a whole | Section 7 |
| `pieces` is off, the store has pieces, an `upsert` replaces an owner | The new version is cut. It owns its old pieces again. Every other piece is own, never a pointer | I1 to I3 with no new pointer |
| A purge (`purge_deleted`) | Segments with dead documents are written again | A dead owner's text leaves the files. An adopted piece is in the adopter's document |
| A big trace (256 spans or more, `Big`) | The table and the runs on the facts are found by span id and by number | No pass over the trace in `apply` |
| A trace with more spans than `trace_cache_spans` | Never in the cache; its table lives for one commit | Misses (3.6). An `upsert` goes through 4.4 |
| The import (`upsert`, time order, one thread; D53) | New traces: `PendingTrace::new`, no old version, no read | As today |

None of these needs a rewrite of another span, but the hard upsert. Only the hard upsert forces a commit.

## 5. Reads through owners

### 5.1 One helper

`Fields::text` and `Fields::text_start` (`span.rs`, D87) take a document today. With pointers they take a document, its segment, and a finder of owners.

- No `r_in` value: the values of the field in order, then the end bytes. As today.
- Else, for each number of the recipe: own (in `p_in`): the value at that place. A pointer: from its owner.
- **Finding owners.** In each segment whose `started_at` range covers the hour of the span (the header of the column): the list of the term `trace_id`; for each live document, the runs of `p_in` and `p_out`. Columns only. Then the owner documents that are needed are read, in doc store order, and only the values that are needed are copied out (a reader of chosen values, as `ParentOf` in `export.rs` reads one field).
- A piece with no live owner is an **error** ("the store is damaged"), never a shorter text.

### 5.2 Each read call

| Call | Today (code read) | With pieces | Other documents read |
|---|---|---|---|
| `get_trace` (`query.rs`) | every stored document of the trace, in doc store order | The same documents. Every owner is one of them | **None** |
| `get_span` (`export.rs`: one document, `get_store_reader(0)`) | one stored document | The document and its owners, with a store reader that keeps a few blocks (`doc_cache_blocks`: 4 blocks of 1 MB) | Median 0 to 2, 99th percentile up to 90 (**measured** in the bench, step 1d). Blocks unpacked: **OPEN** (5.3) |
| `trace_spans` | columns, and the parent id (`ParentOf`) | No change | None |
| `export` | spans in time order; a segment is opened at its earliest start and dropped after its last span (`Export::next_row`) | Each line needs the whole text. Owners are looked for in every segment the export still holds, opened or waiting (it holds a `SegmentReader` of each from the start). A segment is let go only after the export has passed the end of the hour of its last span. A cache of own pieces by number, 64 MB | The owners of each span, once while they are in the cache. **Not measured** |
| `search_query` with `preview_chars` | one stored document for each row, in doc store order (D73) | The first characters of each text. If they are in a pointer: its owner | 5.3 |
| `find_traces`, `find_sessions`, `get_session` with previews | from the summaries (D71) | No change: `SpanFact::of` takes the previews from the whole span, on the caller's thread | None |
| `Running`, the summary | facts, and the two previews | No change | None |
| The writer's `stored_texts` (`commit_inner`: the preview of an old span) | one stored document | As a preview of 200 characters | 5.3. Counted by `testing::WORK[7]` |
| The writer, 4.3 and 4.4 | | New reads | Counted (4.3) |

An export with a text filter keeps the whole searcher (the query of 6.3 holds it). Today it keeps the segments only.

### 5.3 The page of 50 results with previews

Today: 2.9 to 6.2 ms for 50 rows, one block for each row (D74). `AGENTS.md`: never add a read of a stored span to a list without a count of the blocks it unpacks.

- A row whose text starts with an own piece reads no other document. 200 characters are inside the first piece for a text of one-byte characters (a piece is 256 bytes or more).
- A row whose text starts with a pointer reads its owner. The owner is a span of the same trace and hour; with one indexing thread it was written close to the row. **How many more blocks: OPEN.**
- **The count comes first** (step 3a): a test like `disk::page` on `real-lmcache` and `heavy`: stored documents read and MB unpacked for the page, with pieces on and off. `testing::PREVIEW_READS` gets a third number: owner documents read.
- **The rule that keeps the page cheap, if the count is more than 2 times today's MB**: the span keeps the first 200 characters of a text that starts with a pointer in `pv_in` / `pv_out`. A preview of 200 characters or fewer then reads one document for each row, as today, on every data set. The fields are in schema 11 so that this needs no new format. Their bytes: **OPEN** (stored only; the same start repeats in the block of a trace, so it packs well).
- A preview of more than 200 characters reads owners. It does today read the whole stored span.

## 6. Search in the store

`Store::build` (`query.rs`) makes one Tantivy query that gives span documents. That stays, so `find_traces` with span conditions, the joins, the aggregates, `export` and `delete_traces` with a filter do not change.

### 6.1 What `build` makes for `text`

| The text | Today | With pointers in the searcher |
|---|---|---|
| No segment has an `r_piece` term | | **Today's query, the same code.** A store with no pointer pays nothing |
| One word | `input:w OR output:w` | `Word` (6.2) |
| A phrase; each part of `words` | `PhraseQuery` on two fields | `PiecePhrase` (6.3) |
| `contains` / `prefix`, one piece | `RegexQuery` on two fields | `Inside` (6.4) |
| `contains` / `prefix`, several pieces | `RegexPhraseQuery` | The scan search (6.6) until step 3d, then `PiecePhrase` with word sets (6.5) |
| `errorText` | field `error` | No change: `error` is not cut. The fields are named once, in the loop (F39) |

- The query words come from the plain analyzer (`query.rs`, `tokenize`), as today.
- **The text condition goes last in the AND.** In an AND Tantivy does not ask the second query for a segment where the first has no document (F51). Today `build` pushes the text first. Last, a segment that the other conditions rule out costs the text search nothing.

### 6.2 One word: `Word` (from `join.rs`, step 1f)

The union of four lists. The list of a word in `input` and its list in `w_in` never share a span (I2), and together they are today's list.
- When the two lengths of a text field sum to the segment: "all documents", with no walk. Today Tantivy gives that for a list as long as its segment (read by the bench: `term_weight.rs`, `boolean_weight.rs`).
- A count with no deleted document in the segment, and the word in one text field only: the sum of the two lengths.
- A count goes through `Weight::count` (`Count::collect_segment` in Tantivy 0.27, `src/collector/count_collector.rs`), so `Word::count` is used.
- Deleted documents: a list length counts them. "All documents" is still right (every document has the word; the collector drops the dead ones). The sum is used only with no deleted document.
- **Measured** (rough clocks of a busy machine, `results/pieces-1f-rough-time-TABLES.md`: for the direction only): the list of a word at 0.77 to 1.13 times today (the low end is a word that is not in the data). The count of the one word in most spans of `real-wildchat` was 381 times today before this fix (F57).

### 6.3 A phrase: `PiecePhrase` (from `one.rs`)

One `Query`. Its `Weight` holds the searcher (`EnableScoring::searcher`). For a segment X, the answer is A, B, C, and for a long phrase D:

| Part | What | Reads |
|---|---|---|
| A | The plain match in the own text of X (`input`, `output`). Every text that is not cut is here | The lists of the words with positions, as today |
| B | A match of A in a span of a segment Y, inside pieces that are glued: `lo ..= hi`. The spans of X that point to all of them: the list `r_piece = lo` of X, and for two pieces or more the recipe must name the run | A of Y; one `r_piece` list for each match; recipes |
| C | A phrase of 9 positions or fewer over a seam. For each place k of the seam in the phrase: the plain match of the words in `x_in` / `x_out` of Y, at that place of a slot. The slot gives the stitch number; `s_in` and the recipe give (x, y). The span with the stitch is an answer. The spans of X with the list `r_piece = y` whose recipe has x right before y are answers | The stitch lists; one `r_piece` list for each seam found; recipes |
| D | A phrase of 10 positions or more (it can go over two seams): the spans of X that have every word in the own text or in W and a pointer, and are not in A or B, are tested against their recipes. The pieces are read in the text of their owners | As `one.rs`, `Pass::field`, `walk`, `side`. Needs the owner of a piece by its number (6.7) |

Y: X itself, and each segment whose own numbers overlap the numbers that X points to (two ranges, 6.7).

**Why A, B, C are all answers for 9 positions or fewer.** A middle piece has 8 positions or more (C2), so such a phrase lies in one piece or over one border. Inside one piece: the owner has it in its own text (A), every pointer span is in B. Over a border (x, y): a glued pair gives A for the owner and B for the pointers; else it is a seam, and I3 gives a live stitch (C). A span with the seam points to y, or owns y and then has the stitch itself.

**What differs from the bench:**
1. The own numbers of a match come from the runs of `p_in` / `p_out`. B is asked only when the numbers of the match follow each other; else the border is a seam and C has it.
2. The two pieces of a stitch come from `s_in` and the recipe.
3. Every document read in another segment (an owner, a span with a stitch) may be dead. That is sound (1.5). An answer document is checked by the collector, as for any query.
4. The memory of one search is one cell for each segment (`OnceLock`, as `ShortWeight::segs`), not one lock for the search, so the search threads can work on different segments.
5. No `pointed_owner`: the pieces of every match in a cut text are looked up (one read of `o_in`). **Not measured** without it.

**Measured for this shape** (bench, rough clocks of a busy machine, `results/pieces-1f-rough-time-TABLES.md`: for the direction only): phrase kinds at 0.06 to 1.51 times today for the list, 0.05 to 1.67 for the count. Timed for step 1e (F57): 0.10 to 1.44 for the list. The store's search is not timed.

### 6.4 `contains` with one piece: `Inside` (from `join.rs`)

For each text field: one walk of the word list of the text field with Tantivy's regex automaton. A word with the letters gives its list there, and one look-up gives its list in the words field. The words that only the words field of a segment has are kept by the reader (6.7) and tested from that list. **Measured** (rough clocks, the same file): 0.78 to 0.98 times today for the list, 0.81 to 1.00 for the count; four walks were 1.24 to 1.90 (timed, F57).

### 6.5 `contains` and `prefix` with several pieces (step 3d)

Not in the bench. The design: the phrase search with a SET of words at each place.
- Each place of the text is a pattern. The first can have letters before it, the last letters after it; the others are whole words (`contains::query`).
- For a field of a segment, a pattern is opened to the words of that field's word list that match it. Then the match with positions is the one of A, with a union of lists at a place.
- A, B, C and D do not change: they take (span, start positions) from the match. C opens the patterns on the word lists of `x_in` / `x_out`. D opens them on the words fields too.
- **The limit of 16,384 words** (`MAX_WORDS`): counted for each segment and each field a pattern is opened on. Over it: `InvalidQuery`, the same text as today. With pieces a word list of a segment can be shorter than today's (a word of a pointer piece is in the owner's segment), so the limit can stop a query less often than today, never more often. `inside_a_word_limit` must still pass.
- Until step 3d these queries use the scan search (6.6): correct, slow.
- **To measure**: the kinds of `INSIDE_KINDS` on the seven data sets against today's `RegexPhraseQuery`, on a store.

### 6.6 The scan search (step 3a)

The simplest search that is exact with pointers. For one part of a text condition and one text field:
- the plain query of today on the own text, OR
- the spans that have a pointer in that field (`r_in` has a value) and every whole word of the part in the own text or in W: each is read (5.1) and matched in memory against its whole text, with the rule of `contains::query` / the phrase.

It reads a stored span for each candidate. It is for step 3a, for the pieces of 6.5 until step 3d, and after that for tests: a test switch (`testing::SCAN_SEARCH`) makes a store use it, and the fast search must give the same answers.

### 6.7 The reader state of a segment

| Part | Made from | Bytes |
|---|---|---|
| The range of the numbers its spans own | the smallest and the largest value of `p_in`, `p_out` (the column header) | 16 |
| The range of the numbers its spans point to | the first and the last term of `r_piece` | 16 |
| Has W, has stitches, for each text field | "the word list is not empty" | 4 |
| The pieces its spans point to: one bit for each number of that range | one walk of the word list of `r_piece` | the range / 8. **Measured** in the bench: 15 to 131 KB for a data set (F57). Over 8 MB for a segment: not made; a look-up in the word list in its place |
| Are its own numbers in the order of its documents | one pass over `p_in`, `p_out` | 1 |
| The words that only its words field has, for each text field | one look-up for each word of the words field | **Measured** in the bench: 0 to 0.19% of raw, the most on `real-lmcache-new` (`results/pieces-1f-rough-words-<data>.json`, `bytes_of_the_list_of_those_words_that_a_reader_keeps`). At most 4 MB for a segment and field; over it `Inside` walks both word lists of that field, as step 1d did |

- **A function of one segment.** A segment never changes. So the state is made once in the life of a segment and is the same for every searcher. Nothing is done at a commit, and nothing in `on_commit`.
- **When**: at the first text query that needs the part (a phrase: the first five rows; `contains`: the last). Kept in the store by segment id; the state of a segment that is gone is dropped at the next reload.
- **What it costs to make: OPEN.** A new segment of one commit is small. A merged segment of a million spans pays a walk of its `r_piece` word list once, at the first phrase after the merge. To measure on the 10 M store. If it shows: make it after a reload on a search thread.
- **Deleted documents**: the state counts them. A bit can say "maybe" for a pointer that is dead: time, never an answer.
- **Merges**: the merged segment gets a new state. Its numbers need not be in order (the first table, row 1).
- **The owner of a piece by its number** (D of 6.3; a stitch under 8 positions):
  - numbers in order: a binary search in the column, as `one.rs`, `Pass::find`;
  - not in order: among the spans of the trace of the span that is tested (the term `trace_id`, then `p_in` / `p_out`), once for each trace of a search.
  - **Not measured**: how many segments are not in order. An owner that an `upsert` wrote again puts an old number into a new document, so a workload that writes each span at its start and at its end has such documents in most segments. If the by-trace way shows in the times: keep a short sorted list of only the documents that break the order.
- **Read-only stores and the S3 reader**: the same state, made the same way from the files of the segment. On S3 a walk of a word list is a range read: **not measured**.

### 6.8 Lists, aggregates, limits

- **Lists that stop early** (D36, `top_by_time`): the same collector. The answer of a segment needs the stitches and the plain matches of the segments Y of 6.3. With segments in time order these are its neighbours. They are computed when first asked for and kept for the search.
- **Aggregates with a text filter**: `GroupSum` over the same query. On the search threads (`Store::run`) each segment has its own cell (6.3, point 4).
- **`find_traces` with a text condition**, saved facts, saved sums: no change.
- **A phrase is refused** by the rule of open decision C (today: 4,096 positions or more, D82).
- A text condition never goes into `delete_query` (it gets no searcher: Tantivy 0.27 `index_writer.rs`). Today none does: `delete_traces` runs the filter first.

## 7. Crash safety

- **The log** keeps whole spans, masked. A replay sends each record through `prepare_spans` and `Writer::apply` again (`Store::open`), in the order of the log. The tables are empty at `open`.
- **Claim: after a replay I1 to I3 hold and every text reads back equal. The owners and numbers can differ from the run that crashed.**
  1. At the last commit C of the span index, I1 to I3 hold (they hold after every commit: the model test).
  2. Everything the crashed run wrote after C is gone: `remove_unfinished` deletes its segment files. No document of C names a piece of that part: a pointer is always in the same commit as its owner, or in a later one.
  3. The replay starts from C with empty tables. An empty table is a true table (3.4). `apply` keeps I1 to I3 from any true table: a new span makes new pieces (3.6); an `upsert` gets its old version from the index (4.4).
  4. So the replay gives a correct store. It can make a piece own where the crashed run made a pointer: space.
- **`next_piece`** is in the payload of every commit of both indexes (`payload`, three callers: the two commits of `commit_inner`, `finish_spans`). `open` reads it from the span index (`span_sizes`). The numbers that the crashed run gave after C were never committed: the replay gives them again, to other pieces. No committed document has them.
- **`repair`** (a crash between the traces commit and the span commit): the traces index is taken back. It holds nothing of pieces. `finish_drop` and `finish_delete` commit the span index with the `next_piece` that `open` read.
- **The forced commit** (4.3) holds the start of a batch with the log number of the record before it. After a crash the whole batch is applied again: its first spans are upserts of spans that are in the index, with the same text. They own their pieces again (4.4 finds them by hash).
- **A crash after the forced commit and before the next commit**: the store is as before the `upsert`. The replay does the hard upsert again.
- `Durability::None`: no log. A crash loses what was not committed; C is whole.

## 8. Privacy and masking

- **Masking (D77).** `Mask::span` runs in `Store::add` before the log record and before the cut. The pieces, the hashes, W, the stitches and the previews are made from masked text. Replay never masks. No new write path.
- **The table** holds hashes and numbers, no text. The hash keys are not stored.
- **A delete of a user** (`delete_traces`, then `purge_deleted`): every piece, pointer, stitch and word of W is a field of a span document of one trace. A piece is never shared between two traces. The delete removes whole traces; the purge writes the segments again. An adopted piece is in the adopter's document, which is of the same trace.
- **An old version** that an `upsert` replaced stays in its segment as a dead document until a merge or a purge, as today.
- **The reader state** holds words of a segment in memory (6.7). It goes with the segment.
- **No new file kind.** The test `the_bytes_are_gone_after_a_purge` (`tests/delete.rs`) reads every file.

## 9. The switch

- **`Options::pieces: bool`, default false, per open.** It says if this writer makes pointers. It is not a part of the file format (like the block size, D69). A store opens with either value, and the value can change between two opens.
- **`next_piece > 0` says "this store has pieces".** Then reads, searches, deletes and the upsert rule handle them, with the option on or off. With `next_piece` 0 and the option off, a write does today's work.
- Off, on a store with pieces: no new span is cut, and the caller's thread cuts nothing. An `upsert` of a span whose old version owns a piece or has a stitch is cut and owns its pieces again (4.5). The writer thread makes that one cut itself: without rule 2 the cut needs the text alone, so it is the same cut on either thread.
- **`testing::CUT_TEXTS` and `MAGPIE_TESTING_CUT_TEXTS` go away.** The library reads no environment variable. Who used them:

| User | Today | Step 3 |
|---|---|---|
| `tests/pieces.rs`, `tests/model.rs` (`model_cut`) | set the switch before `Store::open` | `Options { pieces: true, .. }` |
| `magpie-stress crash --cut` (`stress/src/main.rs`, `cut()`) | the variable, also for its child processes | `--pieces`: the tool gives it to its children itself |
| `CUT=1 bench/magpie/run.sh` | the variable | `PIECES=1`: the harness sets the option |
| Node, Python | the variable | the option `pieces` of the packages (it is there: `bindings/node/src/lib.rs`, `bindings/python/src/lib.rs`) |
| The server | the variable | a flag `--pieces`, for every tenant store |
| The whole suites with every store cutting (F58) | the variable | Open decision E |

## 10. S3 mode and read-only stores

- The new fields are in the same segment files. The manifest, the lease, the cleanup and the upload (D61 to D65) do not change. Each manifest is about 1.4 KB larger (estimate, 2.1).
- A read-only store (D26, `Follow`, `Pinned`) sees both indexes at one commit. Owner, pointers and stitches are in one commit of the span index. It never cuts and has no table. Its reader state: 6.7.
- A read of one span can read ranges of other segments. A phrase reads the lists of `r_piece` and of the stitches. On a cold store that is more requests: **not measured**.
- A writer on S3 has its files on local disk: the reads of 4.3 and 4.4 are local.
- Tests: `S3_TESTS=require cargo test --release -p magpie-server --test s3` with `pieces` on, and `s3-planted.sh`.

## 11. Memory

| What | Bytes | Method |
|---|---|---|
| One table entry | about 38 | **Estimate** (3.4) |
| One stitch in the table | about 30, and 16 on the span | **Estimate** |
| On each span fact | 8, and 8 for each run of own numbers | **Estimate**. Today a span is about 450 bytes in the cache (**measured**, `cache_memory`) |
| Pieces for each trace | `heavy` 117, `small` 11, `real-swe-smith` 112, `real-wildchat` 7, `real-lmcache` 178, full history 131 | **Counted** in version 2 from `results/pieces-1d-*.json` |
| The queue | 24 for each piece | From the struct |
| The reader state | 6.7 | |

Hard limits:
- **At most 65,536 pieces and 65,536 stitches in the table of a trace** (about 2.5 MB and 2 MB). Over it, at the end of a commit, the entries of the oldest hour go. If one hour alone is over it, new pieces of that hour are not put in.
- **Entries go only at the end of a commit**, never inside one. So "in the table since it was made" (4.2) can be trusted inside a commit.
- `FactCache` counts a piece and a stitch as an eighth of a span against `trace_cache_spans` (500,000 by default). On `heavy` a trace then weighs about two times what it weighs today.
- The table lives and dies with the `Facts` of its trace. No timer of its own.
- Losing an entry is always safe (3.6, 4.4).

## 12. The tests that make it done

### 12.1 The model test (`crates/core/tests/model.rs`)

The reference of the answers (`matches`, `phrase_in`, `State`) knows nothing of pieces and **does not change**. With `pieces` on, every answer must be the answer of today.

**The reference for pointers** is the three invariants. A test-only call (`testing::pieces_of`) lists, for every live span and text field: the recipe, the own numbers, the seams with a stitch, the words of W. After every commit and every reopen the test checks:

1. **Texts**: `get_trace`, `get_span` and `export` against `State`.
2. **I1**: each number of each recipe has exactly one live owner, in the same trace and hour.
3. **I2**: W is the words of the pointer pieces minus the words of the own text, from the reference tokenizer (`tokens`).
4. **I3**: each neighbour pair of each recipe is glued in a live span or has a live stitch; a span that owns the second piece of a seam has the stitch.
5. **Floors**: a store that never makes a pointer passes 1 to 4. The test fails when a seed makes fewer than a floor of: pointer pieces, stitches, pieces owned again by an `upsert`, hard upserts, adopters.

The generator must make these shapes, print how often, and fail under a floor:
- a text that starts with an earlier text of the trace; the same block twice in one text; the input of one span as the output of another; a run of repeats under 512 bytes;
- a phrase inside an own run, inside a pointer piece, over a glued pair, over a seam with its stitch in this span and in an earlier span, over a gap, of 10 positions or more over two seams;
- an `upsert` of an owner with the same text; with a changed middle; with a lost piece that a span names; with a new `started_at` in another hour;
- an `upsert` of the span with the stitch, with and without the seam in the new text; an `upsert` that breaks a glued pair;
- an `upsert` of an owner in the same commit as its pointers, and in a later commit; a span id written twice with `write`, then `upsert`;
- `delete_trace` and then new spans of the same trace in one commit;
- a trace over two hours with the same text in both; a drop that cuts it;
- a reopen between an owner and its pointers, and between a stitch and a later span with the seam (the miss path);
- a reopen with the option off, then upserts of owners;
- big traces (`testing::BIG_TRACE_SPANS` at 1, 6, 256, by seed); `indexing_threads` 4;
- pair scripts, Han and JSON escapes next to a cut (`tests/languages.rs`).

Reference copies (AGENTS.md): no rule of `summarize`, `text_sources`, `matches`, `phrase_in`, `settle_cost` moves. The generator changes (in seeds of their own, as `model_cut`, D88), and `stress/src/main.rs` needs long texts that repeat.

### 12.2 The crash test

`cargo run --release -p magpie-stress -- crash --pieces --durability disk --n 20 --tag pieces-disk`, with `--durability os`, and with `--big-from 2`. Long texts that repeat, upserts of owners, the hard upsert. `Model::verify` reads whole texts after each kill: a pointer to nothing fails it. One new kill point: `testing::ABORT_IN_FORCED_COMMIT`.

### 12.3 Privacy and masking

`the_bytes_are_gone_after_a_purge` (`tests/delete.rs`), each case with `pieces` on. The secret is:
1. in an own piece of a deleted trace;
2. in a piece that other spans of the trace point to;
3. at a cut (in two pieces);
4. in a piece of an old version that an `upsert` lost and nothing named;
5. in a piece that was adopted, and then the trace is deleted;
6. a word that is only in a words field of a span of the deleted trace;
7. a word that is only in a stitch of a span of the deleted trace.

Secrets by the rule of `agent-storage.md` (`unique`, `holding`). After the delete, `purge_deleted` returns `segments_with_deleted` 0.

`nothing_private_reaches_the_store` (`tests/mask.rs`) with `pieces` on and private values in long texts that repeat: in an own piece, in a pointer piece, at a cut, in W, in a stitch. The planted bugs of `results/planted-bugs-anu46.jsonl` again. One new planted bug: the cut runs before the mask.

### 12.4 The others

`testdata/query-examples.json` through Node, Python and the server with `pieces` on. `bench/magpie/run.sh dev zstd9-b1048576` and `... live` with `PIECES=1`. `tests/previews.rs`. `tests/export.rs` (the round trip, pieces on in both stores). `magpie-stress bigtrace` and `bigtrace-work`. `a_cut_text_reads_back_everywhere` (`tests/pieces.rs`) with pointers in its texts. The tests of step 2 that say "the recipe is the own numbers" and "`r_piece` and the words fields are empty" (`the_columns_say_what_the_document_has`) change with 2.2.

## 13. The build order of step 3

Each step ends with every test green, `Options::pieces` off by default, and **a store that is correct with the option on**. Planted bugs go into `results/planted-bugs-anu72-step3.jsonl`; after a change of the generator, plant them again. A timed run is on a quiet machine, on AC power, back to back (AGENTS.md, rule 2).

### Step 3a. Pointers on the write path, reads through owners, the scan search

- **Built**: schema 11. The option is real; the test switch and the variable go. The cut and the hash on the caller's thread, the values on the writer thread (3.2, 3.5). The table (3.4), the copy rule, W, the stitches, `s_in`. The upsert rule (4.2) and the old version from the index (4.4). The hard upsert in its simple form: commit, then the whole trace and hour is written again with every piece own. The reads (section 5). `Word` (6.2). The scan search (6.6) for everything else. The byte counts (3.8) and the limits (section 11). The gap of open decision C, if taken.
- **Tests**: 12.1 (all five checks), 12.2, 12.3, 12.4.
- **Planted bugs** (each must fail a test):

| # | Bug | Caught by |
|---|---|---|
| 1 | The new version of an owner gets new numbers for the pieces it still has | model, I1 |
| 2 | A lost piece that a span names is not handled | model, I1 |
| 3 | POINTED is not set for a pointer of the same commit | model, I1 |
| 4 | An owner that moves to another hour owns its pieces again | model, with a drop |
| 5 | The table outlives `delete_trace` | model |
| 6 | The old version is not read on a miss | model with a reopen; crash test |
| 7 | Only the first copy of a span id counts as the old version | model |
| 8 | The forced commit is left out | model (an owner and its pointers in one commit) |
| 9 | The hash has no hour | model, with a drop |
| 10 | A table entry goes in the middle of a commit | model with a small limit |
| 11 | The rest of the batch is not applied again after a kill in the forced commit | crash test |
| 12 | `uncommitted_bytes` counts nothing | a test of the commit count |
| 13 | No gap between two own runs | model (a phrase over a gap) |
| 14 | W has all words, or only those of the first pointer | model, I2 |
| 15 | A span that owns the second piece of a seam makes no stitch when one is in the table | model, I3 |
| 16 | An `upsert` of the span with the stitch makes no new stitch | model, I3 |
| 17 | `s_in` names the piece before the seam | model, I3 |
| 18 | A read takes a deleted document as the owner | model, after an `upsert` with no merge |
| 19 | The export lets a segment go before its hour is passed | `tests/export.rs`, two segments in one hour |
| 20 | With the option off, an `upsert` of an owner does not own its pieces again | a test of its own |
| 21 | `r_in` is left out for a text with a pointer to the span itself | model, texts |
| 22 | A copy goes into the table in place of the first owner | model, I1 after an `upsert` of the copy's span |

- **Measured**: the store bytes of all seven data sets from a real store (`PIECES=1 bench/magpie/run.sh <data> zstd9-b1048576`), by field (`disk::parts`): `s_in`, the saving of 2.2, the cost of no rule 2. The page of 50 with previews (5.3). Stored documents read for `get_span`. The counters of 4.3 in the live scenario and in `magpie-stress updates`.
- **Stop rule**: a store larger than today on a data set where the bench is smaller: find the cause before 3b. A text that does not read back or an answer that differs: stop.

### Step 3b. The fast search

- **Built**: the reader state (6.7). `PiecePhrase` A, B, C, D (6.3). `Inside` (6.4). The text condition last (6.1). The scan search stays for the pieces of 6.5 and as a test switch.
- **Tests**: the model test with the fast search and, in seeds of its own, with `testing::SCAN_SEARCH`: the same answers. The checks of the bench on a store.
- **Planted bugs**: the 15 bugs of step 1f (`results/pieces-1f-planted-bugs.jsonl`) and the 31 of step 1e, where their rule is in the store's code. New: B is asked for own numbers that do not follow each other; a dead document is given as an answer; the state of a merged segment says "in order" when it is not; the bits of the pieces of a new segment are not made; a segment Y is left out when it is not the segment of the span.
- **Measured (timed)**: the kinds of F57 and of step 1f on a store, with segments in time order; each kind also inside an AND with a trace id and with a time range of one hour; a count on the search threads; the first phrase after a merge on the 10 M store.
- **Stop rule**: a kind more than 3 times today on real data: the option stays off where search matters, and a FINDINGS section says why. A phrase with a trace id more than 3 times today: build the search that tests the spans the filter gives (risk 2) before 3c.

### Step 3c. Adoption

- **Built**: `Writer::adopt` and the loop of 4.3 in place of "the whole trace and hour again". The simple form stays behind a test switch: both must give stores with the same answers.
- **Tests**: the model shapes of the hard upsert, with floors. The crash test with `ABORT_IN_FORCED_COMMIT`.
- **Planted bugs**: the adopter gets new numbers; the adopter is cut again and not built from its recipe; a lost stitch is not handed on when no piece is lost; a broken glued pair is not seen; the adopter keeps its old W; a need whose only span is not committed is dropped; the old version is deleted before the adopter read it.
- **Counted**: hard upserts, forced commits and adopters for each 1,000 upserts in the live scenario, `magpie-stress updates`, `soak`, and one real export loaded through `magpie-server` (OTLP, so `upsert`).
- **Stop rule**: more than 1 forced commit for each 1,000 upserts in a run that is like real traffic: take open decision F again (wait for the timer) and measure the write rate.

### Step 3d. `contains` and `prefix` with several pieces

- **Built**: 6.5.
- **Tests**: `INSIDE_KINDS` with pointers; `inside_a_word_limit`; the scan search as the reference.
- **Planted bugs**: the patterns are not opened on the stitch fields; the limit counts one field only; the first pattern is taken as a whole word in a stitch.
- **Measured (timed)**: the kinds against today's `RegexPhraseQuery` on the seven data sets.
- **Stop rule**: as 3b.

### Step 3e. What makes the store smaller, one thing at a time

Each is measured in the bench first, then in the store, and kept only when it changes no answer and the store is smaller: rule 2 of the cut (open decision B); the size of a stitch and the copy rule, from the timed bench run; `pv_in` / `pv_out` if the count of 5.3 asks for it; the ideas for the gap and for W (section 14). **Stop rule**: a thing that saves under 0.1 point on every data set is not built.

### Step 4. Times and memory. Step 5. The default

As version 2. Before the option can be the default, timed with `pieces` on against off, the same build, back to back:
1. The load of all seven data sets, and the live scenario.
2. Q1 to Q8 and Q12 to Q23, and every kind of 3b and 3d, on a store.
3. The page of 50 results with previews; `get_span`; `get_trace`; `export` of a whole store.
4. An `upsert` load: a parent at its start, its children, the parent at its end, in one commit and over several.
5. A restart in the middle of a load, then the load goes on, with the bytes lost to it.
6. `bench/import/run.sh` once, and a second time over the same store.
7. A 10 M span run of `magpie-scale` with `segments`, `delete --user user_0` and `retention`.
8. `magpie-stress bigtrace`: one trace of 100,000 spans: `get_span`, and the writer's work for each batch.
9. Peak memory of each load (`phys_footprint`).

**Stop rules of step 4**: a load more than 20% slower on a data set with few repeats (`real-wildchat`); a word search more than 1.2 times today's; any search kind more than 3 times today's on real data; peak memory of a load more than 25% up; "segments that cover one moment" above 1.0 on a 10 M store. Each one: the option stays off, and a FINDINGS section says why.

## 14. Risks, and what could make us lose

| # | Risk | What would settle it |
|---|---|---|
| 1 | **The hard upsert** is rare and has many parts: a commit in the middle of a batch, three kinds of need, reads, a span built from its recipe. A miss is a wrong answer that no error shows | Checks 2 to 4 of the model test after every commit, with floors; the simple form of 3a as a second way to the same answers; the crash test with the new kill point |
| 2 | **A phrase next to a filter that picks few spans.** Today the phrase is asked only for the spans the filter gives. `PiecePhrase` makes the whole answer of a segment first. A common phrase in a big segment with `traceId` could cost many times today | Step 3b times it. The text condition last ends it for whole segments. If it shows inside a segment: a second way of the search that tests each span the filter gives against its recipe (the test of D) |
| 3 | **A count or a sum on the search threads**: the bench holds one lock for a search | One cell for each segment (6.3). Step 3b times a count with the threads on |
| 4 | **The writer thread** does more: the table, the values, a tokenizer pass for each text with a pointer. On `real-lmcache` that is every span | Step 4, run 1; a profile of the load. If it is the slow thread: the pass for W and the stitches on a helper thread, in the order of the queue |
| 5 | **A forced commit is a new lever for a client**: an `upsert` made for it forces a commit and a rewrite | The counters of 3c; open decision F. The size of the rewrite is bounded (4.3) |
| 6 | **Bytes lost at a miss** (after a restart, an eviction, an `upsert` of a span of a trace that left the cache) | Step 4, runs 5 and 6. If it is more than 1 point of raw: open decision G, or a column with a hash of each own piece (schema 12; **estimate** of version 2: 0.04 to 0.71% of raw) |
| 7 | **The owner by number** where the numbers are not in order (6.7) | Step 3b counts the segments not in order after an import, after `soak`, with `cluster_by_trace`; then the short list of 6.7 |
| 8 | **A read of one span of a very big trace** looks at the own runs of every span of the trace in the hour | Step 4, run 8. If `get_span` is more than 2 times today's: a cache of owners for a trace and hour in the reader |
| 9 | **The page with previews** reads one more block for a row | 5.3: the count, then `pv_in` / `pv_out` |
| 10 | **The first phrase after a big merge** pays the reader state of the merged segment | 6.7: measure; make it after the reload |
| 11 | **`indexing_threads` above 1**: owner and pointer of one commit in two segments. The deletes go by operation number, so it should hold | The model test with 4 threads |
| 12 | **S3 cold reads** of one span and of a phrase touch more ranges | Count requests on a cold reader on `real-lmcache`, pieces on and off |
| 13 | **Positions are 32 bits.** With a gap of 4,096 a text of more than about 500,000 gaps runs out | The writer makes no pointer in a text once its positions pass 2^31. A unit test with a small limit. With a gap of 64 the limit is 64 times farther |
| 14 | **The times of step 1f are rough** (a busy machine). The size of a stitch can still change | The timed bench run, before 3b |
| 15 | **Pieces shared between traces** would find up to 18 points more on real coding traces (first design, counted) | Not in this build |

### The two cost items: can they be cheaper with no wrong answer?

**The gap of 4,096 positions** (0.56 points on `real-swe-smith`, 0.04 on `heavy`, measured).
- The idea: a phrase can match over a gap only when the query itself has a HOLE as long as the gap. Two words of a query that follow each other are n + 1 positions apart when n words too long to index are between them (`tokenize` keeps the positions). In the index, the last word before a gap and the first word after it are G + 1 positions apart or more. So a match over a gap needs G words too long to index in a row in the query. The length of the phrase does not matter.
- So: a gap of 64 positions, and a phrase is refused when it has 64 or more words too long to index in a row (each is 256 bytes or more: 16 KB of such words with nothing between). The limit "4,096 positions" (D82) can then go.
- **Measured** (bytes only, `PIECES_GAP`, every text read back): 64 against 4,096 saves 0.56 points on `real-swe-smith` and 0.04 on `heavy`; 512 saves 0.48 on `real-swe-smith`.
- **To prove before it is used**: a unit test of the claim on mixed texts with words too long to index next to a gap (`tokenizer.rs`); the model kind "a phrase over a gap" with long words; `RegexPhraseQuery` with the same places. Do not build more than the number and the new refusal.

**The words fields** (5.1% of raw on `small`, 6.6% on `heavy`; about 1 byte for each (span, word) entry, counted).
- Fewer entries is the only way: an entry is one word of the pointer pieces of one span. A search through the pieces in place of W was measured: too slow for common words (F51, F52). So W stays.
- Idea 1: **the copy rule by cost.** A run of pointers saves about 0.4 bytes for each of its bytes (the store / raw of own text) and costs about 1.2 bytes for each word it adds to W. The writer has both numbers when it makes W. A run that costs more than it saves stays own. A copy is always correct (the bench: `1f-a-stitch-for-every-seam` and the sweep of `own-under` change no answer). **To measure**: a bench sweep on `small` and `real-wildchat`, bytes only.
- Idea 2: **one words list for a span, not one for each text field.** No query asks for the input alone (`Store::build` names `input` and `output` together). One list drops the words that both texts have and the words that the own text of the other field has. It makes the count of 6.2 weaker (the two lengths no longer sum to today's list). **To measure**: the entries saved (a count over the seven data sets), and the count of the word in most spans of `real-wildchat`.
- Do not build either before its bench number.

## 15. Open decisions

| # | Decision | Option 1 | Option 2 | Pick |
|---|---|---|---|---|
| A | A lost piece of an owner that is replaced | **Adoption**: one span that needs it is written again from its recipe, the same number (4.3). One way for a lost piece, a lost stitch and a move to another hour. No new field, no change of reads or search | **The new version keeps the lost piece** in a field of its own. No rewrite, no forced commit. Three more fields, a third text field in every read and every phrase, and it does not cover a move to an earlier hour (a drop would take the keeper and leave the pointers) | **1** |
| B | Rule 2 of the cut (0.05 to 0.73 points, measured in the first bench step) | **Not in 3a. In 3e on the caller's thread**, with a small table of text ends of its own (the first 16 bytes, the length, a hash). An end it does not know costs space only. The cut stays a matter of the caller's thread | On the writer thread, as version 2: a second tokenizer pass for a text where a known end is found | **1** |
| C | The gap | **64 positions**, and a phrase with 64 words too long to index in a row is refused (section 14). The limit of 4,096 positions goes. It changes D80 and D82, the three READMEs and three cases of `query-examples.json` | Keep 4,096 and D82 | **1**, if the test of the claim passes in 3a. Else 2 |
| D | A preview of a text that starts with a pointer | **Count first** (5.3). `pv_in` / `pv_out` are in schema 11, empty. Fill them only if the page unpacks more than 2 times today's MB | The pieces that hold the first 200 characters of a text are always own. No new field. Their words are indexed again in each span: **estimate** 0.6 to 0.8% of raw on the two data sets with whole histories (one piece of about 170 words for each text with a recipe: 67,274 and 427,551 texts, `results/pieces-real-TABLES.md`; about 1.3 bytes for a word in lists and positions) | **1** |
| E | The whole test suites with every store making pointers | **A cargo feature** (`pieces-default`) that makes `Options::default().pieces` true. Never in a release build. The packages build with it for that run | A test-only environment variable with a new name | **1**: the library reads no variable |
| F | The commit of a hard upsert | **At once** | Wait for the commit timer (at most 500 ms): the writer takes no other write in that time | **1**, with the counter and the stop rule of 3c |
| G | An `upsert` on a miss | **Read only what the old version owns** (4.4): columns, and its stored document when it owns a piece | Read the old version whole, through its owners, and put all its pieces into the table: no space lost, one read like `get_span` for each such `upsert` | **1**, then the numbers of step 4, runs 5 and 6 |

## 16. Decisions for PLAN.md when this is built

- The three invariants are what "correct" means for pieces; the table is memory only (1.5, 3.4).
- A seam gets a stitch in the first span that has it, and in every span that owns its second piece; `s_in` / `s_out` say which seams of a span have one (2.1, 3.5).
- A text with no pointer has no recipe column (2.2).
- The cut and the hash run on the caller's thread; every decision that needs another span runs on the writer thread, in the order of the log. The hash has 128 bits and the hour in it (3.2, 3.3).
- The upsert rule: the same numbers again, found by hash, in the same hour. A hard upsert commits first and writes one span again from its recipe (4.2, 4.3).
- The reader state is a function of one segment. No code assumes that piece numbers follow document numbers (6.7).
- `Options::pieces` is per open and not a part of the format; `next_piece > 0` turns the handling of pieces on (section 9).
- The scan search is the reference of the fast search (6.6).
- Open decisions A to G, as taken.

## 17. Sources and limits

- **Measured**: `results/pieces-1f-TABLES.md` (bytes, checks, the gap, planted bugs), `results/pieces-1f-<data>.json` (`counts`, the parts by field), `results/pieces-1f-rough-time-TABLES.md` (rough clocks: not timed results), `results/pieces-real-TABLES.md` section 7 (rule 2), `results/pieces-1d-TABLES.md` (documents read for a span), `docs/FINDINGS.md` F48, F50, F51, F52, F54, F56, F57, F58, `docs/PLAN.md` D74 to D88.
- **Counted for this document**: the bytes of a W entry (1.6), from `results/pieces-1f-<data>.json`.
- **Read in the code**: `crates/core/src/cut.rs` (all); `span.rs` (`schema`, `Fields::to_doc`, `number_pieces`, `text`, `text_start`, `from_doc`, `stored_text`); `store.rs` (`Options`, `CommitInfo`, `PendingTrace`, `Facts`, `FactCache`, `testing`, `Prepared`, `Writer::number`, `apply`, `repair`, `forget`, `finish_drop`, `finish_spans`, `commit_inner`, `run`, `payload`, `span_sizes`, `Store::open`, `submit`, `add`, `prepare_spans`, `doc_cache_blocks`, `create_index`); `store/delete.rs` (the calls of `commit`, `ByNum`, `forget_nums`); `trace.rs` (`SpanFact`, `FactColumns`, `committed_facts`, `trace_nums`); `query.rs` (`search_query`, `get_trace`, `build`, `tokenize`, `stored_texts`, `run`); `contains.rs` (all); `export.rs` (`ParentOf`, `trace_spans`, `get_span`, `Export`); `tokenizer.rs` (`analyzer`, `field_analyzer`, `GAP`); `merge.rs` (`compute_merge_candidates`); `bench/magpie/src/pieces.rs` (`Cutter::cut`, `TraceTable`), `pieces/stay.rs` (`Kept`, `Pointed`, `Table`), `pieces/one.rs` (all), `pieces/join.rs` (`Ctx`, `Word`, `Inside`), `pieces/index.rs`; `stress/src/main.rs` (`cut`); the option in `bindings/node/src/lib.rs` and `bindings/python/src/lib.rs`.
- **Read in Tantivy 0.27.0**: `src/indexer/merger.rs` (`open_with_custom_alive_set`, `get_doc_id_from_concatenated_data`, `write`); `src/indexer/segment_manager.rs` (`start_merge`); `src/indexer/segment_updater.rs` (`start_merge`); `src/collector/count_collector.rs` (`Count::collect_segment`); `src/query/weight.rs` (`Weight::count`); `src/postings/postings_writer.rs` (`POSITION_GAP`).
- **Not read again for this version, taken from version 2**: `drop_inner`, `delete_inner`, `rollup::Taken`, the S3 code.
- **Limits.** One machine. Nothing of step 3 is built, and no line of this design has run. The bench numbers are from throw-away indexes with 1 to 19 segments, one thread, no deletes, no `upsert`, no merge that changes the order of documents. The times of step 1f are rough. `real-lmcache` and `real-lmcache-new` hold the same runs. The claim of open decision C, the cost of `s_in`, the saving of 2.2, the cost of no rule 2 in this index shape, the reader state of a merged segment and the hard upsert are from reading and counting, not from a run.
