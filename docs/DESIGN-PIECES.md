# Design: keep and index a repeated piece of text once (ANU-72)

**Status: DESIGN. Nothing here is built.** Date: 2026-12-01. Base: `main` at `fbd84a2`. One machine.
Numbers marked **measured** come from files in `results/`. Numbers marked **counted** come from a counting program of this session (`/tmp/anu72/cut.mjs`, outputs in `/tmp/anu72/out/`; its rules are in section 13). Numbers marked **estimate** are computed from counts; the method is next to each. No time was measured for this document.

The goal: the smallest trace store, and far ahead on agent traces, with phrase search and privacy deletes that stay exact.

> **Timed on 2026-12-01 (step 1b, FINDINGS F51): this design is not built as it is (PLAN D75).** With the search made cheaper (step 2 by a term on the span for each piece, the border of a phrase from its rarest word), phrases are faster than today where text repeats (0.15 to 0.93 of the time), but a search for a common word or two words is 2.4 to 34 times slower on every data set and its count 30 to 263 times. The stop rules of the build plan (step 3) would not hold: a phrase is more than 3 times slower on `small`, `real-swe-smith` and `real-wildchat`, and a common word on `heavy` takes 9 ms for its list (the rule for Q2: at most 5 ms). Two changes are being measured (step 1c): the words of a span stay in a list on the span, without positions, so a word search is today's search; only a text that repeats goes to pieces. Sentences 2, 3 and 5 of the summary below change with them.
>
> **Step 1d, 2026-12-01 (FINDINGS F54, PLAN D78): the shape to build on.** No piece documents: a new piece stays in the span that brings it (stored, indexed with positions as today); a piece of an earlier span of the trace and hour is a pointer (recipe, `r_piece` term, its words in W). Measured on throw-away indexes: smaller than today on all seven data sets (`heavy` 0.243, `real-lmcache` 0.041, the four low-repeat sets 1.4 to 4.1 points under today), a word search at today's time, every text read back equal, 0 wrong answers. Open: phrases are 1.5 to 10 times slower where text does not repeat (step 1e), and a span that others point to can be replaced by `upsert` (proposal: the new version keeps its piece numbers; a holder document only for a piece that the new version lost and another span still names). The sections below describe the first shape (pieces as documents): read them for the cut rule, the hash table and the lifetimes, not for the documents.
>
> **Step 1c, 2026-12-01 (FINDINGS F52, PLAN D76).** A list of the words of the pieced text on each span (W) makes a word search as fast as today (0.86 to 1.18 of today's time). "Pieces only for text that repeats" keeps repeated text two times and is dropped. With every long text as pieces the store is larger than today on data with few repeats (the words are in two lists) and phrases are 1.5 to 10 times slower there. The next shape (step 1d): a new piece stays in the span that brings it, indexed with positions as today; only a piece that an earlier span of the trace holds is a pointer, with its words in W. Sentences 1 to 3 of the summary below then read: a span keeps its new pieces; a recipe names its own pieces and the pieces of earlier spans.
>
> **Measured on 2026-12-01 (step 1 of the build plan, FINDINGS F48).** A throw-away index with the documents of this design gave real bytes within 2.0 points of the estimates below, and on real agent runs with the whole history in each call (`real-lmcache`, F47): 0.036 of raw with today's blocks and 0.027 with zstd 9 and 1 MB blocks (today 0.495). Every stop rule of step 1 holds. **Section 3.9 is too low for word searches**: counted steps are 8 to 163 times today's, because the list of a trace also holds its pieces and each recipe has 5 to 21 values. A piece document costs 22 to 25 bytes (not 20), a recipe run 3.7 to 5.5 (not 5). Changes to make before step 2: the trace term of pieces and of spans in two fields; find a border from the rarest word of a phrase; a recipe value with 8 bits for the run length and the hour as the piece time.

## Summary

**The design in ten sentences.**

1. A text of a span (input or output) of 256 bytes or more is cut into pieces of about 1 KB, and a piece is kept once for each trace and hour.
2. A piece is a new kind of document in the span index: its text is stored, and its words are indexed with their positions, between a start mark and an end mark.
3. A span keeps a recipe for each long text: the numbers of its pieces, in two columns; a short text stays on the span as today.
4. The content decides where a cut is (a rolling hash); the cut then moves to a place where no word is cut, and a piece in the middle of a text has 8 words or more, so the words and their positions are exactly those of today.
5. A text query has two steps: find the pieces with normal Tantivy queries, then find the spans of the same traces whose recipes hold those pieces, with a pass over columns.
6. A phrase that crosses a border is found with the marks: the left piece ends with the first words, the right piece starts with the other words, and the two pieces are neighbours in one recipe.
7. The join is one Tantivy query that gives spans, so the other filters, the trace joins, counts, lists, cursors and sums above it do not change.
8. No count of users is stored: a piece goes with its trace (delete), with its hour (drop), or when the writer sees that no live span of its trace uses it (upsert), always in the same commit of the same index as the spans.
9. A piece is never shared between two traces, so never between two users; the hash that finds repeats is in memory only.
10. The public API, the write log, the two-commit order, the merge rule and the S3 files do not change; the schema version does.

**Expected sizes** (store bytes / raw bytes; section 8 has the parts and the method).

| Data set | Today (zstd 3, 16 KB blocks) | Settings only (zstd 9, 1 MB blocks) | Pieces, blocks as today | Pieces, zstd 9 and 1 MB |
|---|---|---|---|---|
| `heavy` | 0.722 measured | 0.418 measured | **0.22** estimate | **0.18** estimate |
| `small` | 0.542 measured | 0.457 measured | 0.44 estimate | 0.37 estimate |
| `real-swe-smith` (as recorded) | 0.437 measured | 0.332 measured | 0.36 estimate | 0.29 estimate |
| `real-wildchat` | 0.732 measured | 0.631 measured | 0.71 estimate | 0.62 estimate |
| swe-smith with the full history in each model call | 0.41 estimate | 0.23 estimate | **0.042** estimate | **0.034** estimate |

Reference points, measured on `heavy` only (`results/TABLES.md`): OpenObserve 0.33, ClickHouse with a text index 0.39, Quickwit 0.41.

What the table says in plain words:
- Where text repeats inside a trace, the gain is large: `heavy` goes under every rival with today's small blocks, and agent traces with the full history become 5 to 7 times smaller than "settings only".
- On real coding traces as recorded the gain is 4.5 points with the same block settings (0.332 to 0.287). Pieces with today's small blocks (0.36) are not smaller there than big blocks alone (0.33). A third of their repeats are between traces, and this design does not share between traces (section 5.2 says what that costs and section 10 has the later step).
- On chat data without history there is almost no gain. That is expected: 18% of that text is a repeat inside a trace.

**The three biggest risks.**

1. **Search work.** A word that is in very many pieces costs more than today: up to 7 times more list entries on `heavy` for a word that is in every span. And every query tests the recipes of all spans of the traces that match: 4 to 25 times more steps than answers for a word in 1% of the texts (counted in section 3.9). A rare word stays small (under 1,300 steps on every data set). Nothing was timed. Step 3 has a stop condition.
2. **Exactness at the borders.** The answer of a phrase depends on three things that must agree: the cut rule, the tokenizer, and the border rule of the query. A fault gives wrong answers with no error. The model test must make borders often, and each rule needs a planted bug that the test catches (section 10).
3. **A second kind of document in the span index.** Code that takes "every document of the span index" as a span (4 places found, section 1.6) becomes wrong without an error message. A wrong count is caught by the model test at once; this is why the design puts the risk there and not in the delete paths.

**The first step** (one day, no change of the store): a `magpie-bench pieces` command that cuts a data file with the real tokenizer, builds a throw-away Tantivy index with piece documents and recipe columns, and reports the real bytes by part. It replaces the estimates above with measured bytes on the five data sets.

**What changed against the sketch** (details in each section):

| The sketch | This design | Why |
|---|---|---|
| A piece is shared by all spans of one hour | Shared by the spans of one trace in one hour | A delete needs no "who else uses it" check; nothing is shared between users; the join can go by trace. The price is counted: 0 to 1 point of repeats on `heavy` and full history, 18 points on swe-smith as recorded |
| The recipe is an indexed field; its words are piece numbers with positions | The recipe is a column of runs of numbers | The indexed way needs one dictionary lookup for each piece that matches. A column is read in one pass |
| Text under 256 bytes stays inline inside a recipe | A text is all inline or all pieces, plus an end with no word in it | Inline text between pieces would make a phrase cross from one index field to another |
| A piece has a strong hash and a word count as fields | No hash on disk. No word count | The hash is needed only while the writer has the trace in memory. The marks say where a piece starts and ends |
| A phrase across pieces is a phrase query on the recipe field | Two phrase queries with marks on the pieces, then a check of neighbours in the recipe | Exact, with standard Tantivy queries, and it also covers three pieces and more |
| A cut by content only | The same, plus: the end of a text that an earlier text of the trace had is found again by its start | Without it, each model call stores the end of the call before again: 31% more piece bytes on full history, 41% more on `small` (counted) |
| A privacy delete "removes a piece when no live span uses it" | A piece carries the trace number and the start time of its spans, so the deletes of today remove it with no new code | No step that can be forgotten in a delete path |

---

## 0. Words used

- **Piece**: a part of a long text, about 1 KB, kept once per trace and hour.
- **Recipe**: the ordered list of the pieces of one text of one span.
- **End bytes**: bytes at the end of a text that hold no word (`"}]`, a line break). They stay in the recipe.
- **Inline text**: a text under 256 bytes. It stays on the span document, as today.
- **Mark**: a made-up word that the tokenizer can never make. The start mark is at position 0 of each piece, the end mark is after its last word.
- **Position**: the place of a word in a text, counted in words from 0. A word that is too long to index (256 bytes or more) keeps its position (`tokenizer.rs`).
- **Scope**: the set of spans that can share one piece. Here: one trace, one hour.
- **Span list / word list / places**: as in F46: the list "word to documents", the list of the different words, and the positions.

## 1. The data model and the file format

### 1.1 Where a piece lives: three options

| | A. A new document type in the span index | B. A third Tantivy index `pieces/` | C. Own files outside Tantivy |
|---|---|---|---|
| Commit | One commit holds a span and its pieces. Tantivy makes it all or nothing | A third commit. Two crash windows more. `repair` must also handle "pieces yes, spans no" | Own crash rules, own log |
| Readers | The two indexes of today, pinned at one commit (D26) | Three indexes at one commit: `Follow`, `Pinned` and the S3 manifest change | A new file kind in every reader |
| Time order, drops, purge | Pieces sit in the segment of their spans: files still go whole (D35, D40), and a purge writes the piece away with the same merge (D47) | A second merge rule to keep in step with the first | Own garbage collection, own purge |
| S3 | No change: the same segment files | One more index in each manifest | A new upload path |
| Word index | Tantivy | Tantivy | We would write an index: against D1 |
| Cost | Every reader of the span index must tell spans from pieces (section 1.6) | A full disk flush more per commit on macOS (D20) | Months |

**Choice: A.** The reason is the commit. With A, "a live span never loses a piece" is a fact about one Tantivy commit. With B it is a fact about two commits and a repair, and the crash test of the first write log found 3 data-loss bugs in a simpler case (AGENTS.md).

C could give better compression for the stored text (one long compression window, section 9.4). It is not needed now: section 8 shows that the stored text is no longer the largest part.

### 1.2 The piece document

`doc_type` 6 (`DOC_PIECE`), in the span index.

| Field | New? | Options | Value |
|---|---|---|---|
| `doc_type` | no | as today | 6 |
| `started_at` | no | as today (terms, column, stored) | The start time of the span that made the piece. Every span that uses the piece starts in the same hour (rule S1 below) |
| `trace_num` | no | column | The number of the trace (D18) |
| `p_trace` | yes | number, terms only, no fieldnorms | The number of the trace as a term. Also on each span that has a recipe |
| `p_ord` | yes | number, column | The number of the piece inside its trace: 0, 1, 2, ... in the order the writer made them. Never used again while a live piece has it |
| `p_text` | yes | text, stored; indexed with counts and positions, no fieldnorms, tokenizer `magpie_piece` | The bytes of the piece |

A piece has **no** `trace_id`, `span_id`, `kind`, `model`, `user_id` or any other span field. So a query on one of those fields never sees a piece.

Why it carries `started_at` and `trace_num`, the fields of spans:
- `Store::drop_before` deletes with one query, `started_at < cutoff` (`store.rs`, `drop_inner` and `finish_drop`). A piece with the time of its spans goes with them. No new code.
- `Store::delete_traces` deletes with `ByNum`: every document whose `trace_num` column is in a set (`store/delete.rs`). `finish_delete` deletes every document whose `trace_num` has no summary. A piece with the number of its trace goes with it. No new code.
- The merge rule orders segments by the `started_at` column (`merge.rs`, `segment_times`). A segment that holds only pieces (possible with `indexing_threads` above 1) still has a time.

The tokenizer `magpie_piece` is today's analyzer with one filter added between the word tokenizer and `RemoveLongFilter`: it gives the start mark at position 0, moves each word to its position plus 1, and gives the end mark at "number of positions plus 1". The filter sees the words before the long ones are dropped, so the end mark is right also when the last word is a dropped one. The marks are two control characters (U+0001 and U+0002 as one-character words). The tokenizer makes words from letters, digits and marks of scripts only (`tokenizer.rs`), so no text can make them, and a `contains` pattern is made from words, so it cannot match them.

Read in Tantivy 0.27 (`postings/postings_writer.rs`, `index_text`): the position of a word in the index is the position the token stream gives, for the first value of a field. So a filter controls the positions fully.

### 1.3 The span document

| Field | New? | Options | Value |
|---|---|---|---|
| `input`, `output` | no | as today | Only when the text is inline (under 256 bytes). Else not set |
| `r_in`, `r_out` | yes | number, column with many values | The recipe: one value per run. A run is `first p_ord * 2^20 + count`: `count` pieces with numbers that follow each other. A run of more than 2^20 - 1 pieces is two runs |
| `r_in_end`, `r_out_end` | yes | text, stored only | The end bytes (at most 256) |
| `p_trace` | yes | as above | Only when the span has a recipe |
| all other fields | no | as today | as today |

A text is in one of two forms, never mixed:
- **inline**: the whole text in `input` (or `output`), indexed on the span as today;
- **pieces**: `r_in` and `r_in_end`. The text is the pieces of the runs, in order, then the end bytes.

Why no inline text between pieces (the sketch had it): the words of inline text are in the field `input` of the span, the words of a piece are in `p_text` of another document. A phrase from a piece into inline text would need positions that are relative across two documents. With "all or nothing" a phrase crosses only from piece to piece.

Why runs: an agent that sends the whole history makes texts that start with the text of the call before. With numbers given in the order the pieces are made, a long start of a recipe is one run. Counted on the five data sets (rule `1k`, `/tmp/anu72/out/*.json`):

| | recipes | pieces named | runs | runs per recipe |
|---|---|---|---|---|
| `heavy` | 194,181 | 4,115,219 | 932,250 | 4.8 |
| `small` | 914,622 | 1,803,146 | 1,495,529 | 1.6 |
| `real-swe-smith` | 382,268 | 1,047,294 | 535,759 | 1.4 |
| `real-wildchat` | 501,323 | 977,184 | 527,936 | 1.1 |
| swe-smith, full history | 427,551 | 12,078,742 | 6,461,507 | 15.1 |

Runs halve the recipe on full history, not more: each message border breaks a run (section 11, question 7).

**To check in step 1:** Tantivy must keep the order of the values of one document in a number column, also after a merge. Read in `tantivy-columnar` 0.27 (`columnar/writer/mod.rs`): values are sorted inside a row only for text and bytes columns, and only when asked. The merge was not read. If a merge does not keep the order, each value also holds its place in the recipe (16 bits more per run).

### 1.4 How a text is rebuilt, byte for byte

```
text = p_text(run 1, piece 1) + p_text(run 1, piece 2) + ... + p_text(last run, last piece) + end bytes
```

- A cut is always between two characters (section 2), so each piece and the end bytes are valid UTF-8, and the pieces put together are the bytes that came in. JSON text, a U+2028 inside a string and characters of 2 to 4 bytes need no special rule: they are bytes between two cuts.
- To read the pieces of a span: the term `p_trace` = trace number gives the documents of the trace in each segment (its pieces, and its spans with a recipe); the column `p_ord` says which piece each is; the doc store gives `p_text`. `get_trace` does this once for the whole trace.
- A piece that a recipe names and that is not found is an error ("the store is damaged"), never a shorter text.
- `export` writes the full text of each span, as today (D45). An import cuts it again. The round trip test (`tests/export.rs`) covers it with no change of the test. The export keeps the pieces of the traces it is in (a cache with a byte limit), else a trace with the full history would read each piece once per model call.

The public types do not change: `Span` has `input` and `output` as strings. So the write log (JSON of `Span`, D25), Node, Python, the server and `testdata/query-examples.json` do not change.

### 1.5 Schema version and old stores

- `SCHEMA_VERSION` 9. The tokenizer of `input`, `output` and `error` does not change.
- In the same change: the number fields that are indexed (`doc_type`, `started_at`, `has_error`, `is_root`, and the 5 fields of the traces index) lose their fieldnorms. Today they cost 1 byte per document per field for nothing: 9 bytes per span (`results/disk-parts-*.json`, `fieldnorms`; 0.64% of raw on `small`). Tantivy 0.27: `NumericOptions::default().set_indexed()` has no fieldnorms; the flag `INDEXED` has them (`schema/numeric_options.rs`). Results are never ranked, so nothing reads them.
- A store of schema 8 is refused, as every older schema is today (`store.rs`, `payload_seq` and `check_schema`). The way up is the one that exists: `export` with the old build, `magpie-server import` with the new one (D45, D53).
- An old store has only inline texts, and the new format reads inline texts. So an upgrade in place is possible later (section 11, question 5). It is not in this plan.
- `Options::pieces` (default off until step 5) says whether a writer cuts. It is not part of the file format: a store can hold spans of both forms, like the block size (D69). The option stops new cuts only: reads, deletes and the upsert rule of 4.3 always handle pieces that are there.

### 1.6 Readers of the span index that must tell spans from pieces

Found by reading the code. Each gets `doc_type = 0` next to its query, or a skip of documents with no span field.

| Place | Today | Why it breaks |
|---|---|---|
| `query.rs`, `Store::build`: `all_of(must, not, AllQuery)` | "The span index holds spans only" | A filter with no condition, or with only `not`, would count pieces |
| `query.rs`, `Store::build`: a filter with only a time range | `RangeQuery` on `started_at` | Pieces have a `started_at` |
| `store.rs`, `span_count`: `searcher.num_docs()` | counts documents | counts pieces too |
| `store/delete.rs` and `store.rs`: `rollup::Taken` over `ByNum`, `spans_dropped`, `spans_deleted` in the reports | count documents | count pieces too |

Not broken, checked: every lookup by `trace_id` (`get_trace`, `committed_facts`, `trace_texts`, `trace_spans`, `get_span`, `trace_nums`), every filter with a term of a span field, `DistinctNum` over query results. The scan in `drop_inner` that finds the traces a drop cuts reads `trace_num` and `started_at` of all documents: a piece at or after the cutoff is there only with a span of its trace at or after the cutoff (rule S1), so the answer is the same.

`Store::segments` reports documents: it should report spans and pieces apart.

## 2. Cutting

### 2.1 The rule

For a text of 256 bytes or more:

1. **End bytes.** Take the bytes at the end that hold no word, at most 256, out of the text. They go into the recipe.
2. **A known end piece first.** At the place where the next piece starts: if a piece that ended an earlier text of this trace and hour starts with the same 16 bytes, has the same hash over its whole length, fits, and may stand there (rule 5), take it. Go on after it.
3. **Else cut by content.** A gear hash over the bytes: `h = (h << 1) + GEAR[byte]`. From 256 bytes on, the first place where the top 10 bits of `h` are zero is the wish to cut (one place in 1,024). At 8,192 bytes the wish is forced.
4. **Move the cut to a safe border**, forward: the first place after the wish where the tokenizer has nothing open, and where the piece has 8 words or more. The text ends first: the rest is the last piece.
5. **A safe border** is a place between two characters where the words and positions of the two sides, each tokenized alone, are those of the whole. From `tokenizer.rs` (`WordTokenStream::advance`), the state that can cross a border is: an open run of letters, digits and marks; a pair whose second character comes next (Thai, Lao, Khmer, Burmese, Korean), also across a zero width space; the count of backslashes before a letter (JSON escapes). So a border is safe when the character before it is not a letter, digit or mark, not a character of a pair script, not a backslash and not a zero width space. Between two Han or kana characters it is also safe: each is a word alone.

The cutter does not have its own copy of these rules. It runs the store's tokenizer over the text and cuts between two tokens, at a place that is inside no token (the tokens of a pair run overlap) and that does not follow a backslash. One rule in one place (AGENTS.md: three copies of the tokenizer rules exist already, in `tests/model.rs` and `bench/real/convert.mjs`).

What follows from the rule:
- **C1.** The words of a text, with their positions, are the words of its pieces one after the other. The end bytes have no word.
- **C2.** Every piece that is not the last of its text has 8 positions or more. (The last can have any number.)
- A text with no safe border for a long stretch (a 1 MB hex string, a long run of Thai with no space) gives a long piece. That is the same cost as today for that text. The 8,192 bytes are a wish, not a limit. Counted: the biggest piece is 8,203 bytes on `heavy`, 98,980 bytes on real coding traces, 41,206 bytes on chat data.
- The cut depends on the 32 to 64 bytes before it and on nothing else, so the same text gives the same pieces wherever it stands. After a change in a text, the cuts are the same again a few pieces later.

### 2.2 Why "a known end piece first"

The end of a text is a cut that the content did not choose. The next model call has the same bytes and then more, so there the content cuts later, and the last piece of the call before is stored again inside a longer piece.

Counted, share of the text in pieces that is a repeat, scope "trace and hour", pieces of about 1 KB:

| | cut by content only | plus the known end piece | piece bytes left |
|---|---|---|---|
| `heavy` | 72.2% | 74.4% | 1,310 to 1,205 MB |
| `small` | 25.9% | 47.4% | 581 to 412 MB |
| `real-swe-smith` | 33.8% | 34.1% | 653 to 650 MB |
| `real-wildchat` | 16.2% | 18.3% | 592 to 577 MB |
| swe-smith, full history | 91.6% | 93.6% | 994 to 760 MB |

It needs no knowledge of the format (JSON messages or lines of `role: text`, as `magpie-server` writes them). A cut at message borders would need a parser for each format.

### 2.3 The size of a piece

Counted, scope "trace and hour". "Est." is the estimate of the whole store with zstd 9 and 1 MB blocks (method in section 8).

| Target | `heavy`: repeat / pieces / est. | `real-swe-smith`: repeat / pieces / est. | full history: repeat / pieces / est. |
|---|---|---|---|
| 512 bytes | 75.8% / 1,885,459 / 0.177 | 42.7% / 1,028,282 / 0.281 | 94.5% / 1,194,199 / 0.034 |
| **1 KB** | 74.4% / 1,050,384 / 0.178 | 34.1% / 674,688 / 0.287 | 93.6% / 788,308 / 0.034 |
| 2 KB | 72.0% / 629,314 / 0.184 | 25.6% / 504,591 / 0.297 | 92.6% / 591,563 / 0.035 |
| 4 KB | 68.2% / 413,120 / not computed | 17.8% / 426,881 / not computed | 91.7% / 495,889 / not computed |

- Smaller pieces find more repeats, and need more piece documents and more recipe. In bytes the two almost cancel: under 2 points between 512 bytes and 2 KB.
- Search work grows with the number of pieces (section 3.9). So not the smallest.
- **Choice: 1 KB** (wish from 256 bytes, forced at 8,192). The size is a writer option and not part of the format: a store reads pieces of any size. It can change after step 3 has times.

### 2.4 Other ways to cut, measured

| Way | Result | Verdict |
|---|---|---|
| A whole text is one piece ("message" in `results/disk-repeats-*.json`) | Repeats: 1.6% `heavy`, 24.2% swe-smith (2.5% inside a trace), 1.2% full history | No: an agent text is almost never equal to an earlier one as a whole |
| One piece per line (same files) | Repeats: 50.4% `heavy`, 74.0% swe-smith, 97.4% full history; but 21.6 M pieces named on swe-smith against 1.0 M | No: at about 20 bytes per piece document the 3.2 M different lines cost more than they save, and almost every phrase would cross a border |
| Content cut, and the cut prefers the next line end within 128 or 512 bytes | swe-smith: 33.7% and 33.1%, against 34.1% without (`/tmp/anu72/out/lines-swe-smith.json`) | No gain |
| Message borders first, content inside | Not measured: the data files do not keep message borders, and the server writes messages as lines of text | The known end piece gives the gain of a border at the end of a text without a parser |

## 3. Every query kind

### 3.1 The shape

`Store::build` (`query.rs`) makes one Tantivy query from a `Filter`. Today a text condition becomes term or phrase queries on `input` and `output` of the span. New:

```
a text condition   =  part 1 AND part 2 AND ...            (the parts of today: one for a phrase,
                                                            one per word group between spaces for `words`)
each part          =  the query of today on input/output   (finds spans where an inline text has the part)
                      OR
                      PieceJoin(part)                       (finds spans where a text in pieces has the part)
```

The OR is inside each part, not around the whole condition: a span can have one word in an inline input and the other in an output in pieces, and today that span matches.

`PieceJoin` is a Tantivy `Query`. For each segment it gives a set of span documents, like `InNumSet` and `ByNum` do today. Everything above it in `build` is as today: the other conditions, `and`, `or`, `not`, the time range. Everything that takes a query is as today: `count`, `search_query` with its early stop and cursors, `aggregate_query`, the trace joins (`Plan::Spans` runs the query and collects `trace_num`), `export`, `delete_traces` with a filter.

So "is the answer the same as today" is one question: does `PieceJoin` give exactly the spans whose long text matches. Sections 3.3 to 3.6 answer it for each text kind.

### 3.2 The two steps

**Step 1, pieces.** Run normal Tantivy queries on `p_text` (sections 3.3 to 3.6). For each piece that matches, read two columns: `trace_num` and `p_ord`. Result: for each trace, a short sorted list of piece numbers (for a border: two lists, section 3.4).

**Step 2, spans.** For the spans of those traces, read the recipe columns and test them against the lists. A span is in the answer when the test holds for `r_in` or for `r_out`.

How step 2 finds the spans of the traces, per segment:
- First version: a pass over the `trace_num` column of the segment, a look-up of each number in the set of traces, and the recipe test for the spans of those traces. `InNumSet` (`query.rs`) does the same pass today for every trace join.
- Later (step 4): when few traces match, one dictionary look-up of `p_trace` per trace gives the documents of the trace in the segment. No pass.

Both steps run on one searcher, so on one commit. Pieces and spans are in one index, so there is no "pieces of a newer commit".

The join takes its searcher from Tantivy: `Query::weight` gets it in `EnableScoring` for every search (read in Tantivy 0.27, `query/query.rs`). `IndexWriter::delete_query` gives none, so a query with a text condition must never go there. Today none does: the 10 calls of `delete_query` in `store.rs` and `store/delete.rs` were read. Step 1 runs inside a search, so it reads the segments on its own thread and does not start a second parallel search.

A piece that a commit deleted and that no merge has removed yet is skipped in step 1, like any deleted document.

**Time.** A span uses only pieces of its own hour (rule S1). So for a span segment whose spans start between `lo` and `hi`, step 1 needs only the pieces with `started_at` from the start of the hour of `lo` to the end of the hour of `hi`: a range query on `started_at` next to the text query. The first version runs step 1 once for the whole store. Step 4 runs it per time window, when the list asks for a segment. Then a list of the newest rows reads the newest hour or two, as today it reads the newest segments (D36).

### 3.3 A word, several words

- **One word** (`{"words": "refund"}`): step 1 is a term query on `p_text`. The test: the recipe names one of the pieces. Exact by C1: the words of the text are the words of its pieces.
- **Several words** (`{"words": "refund policy"}`): each part between spaces is a query of its own (D39). A part with one word is as above; a part with several words (`e-mail`, a run of Chinese) is a phrase (3.4). Each part gives its own lists and its own set of spans: the part holds in `r_in` or in `r_out`. The parts are joined by the AND of `build`, each next to its inline query (3.1). That is the rule of today: each part "in input or in output" (`in_either` in `build`). One pass over the columns can serve all parts of a condition.

### 3.4 A phrase

Let the phrase have its words at positions `o_1 = 0 <= ... <= o_m = L - 1`. `L` is its length in positions. Positions with no word between them are words too long to index: the query keeps the gap (`PhraseQuery::new_with_offset` in `build`, as today).

A piece with `n` positions has: start mark at 0, its words at 1 to `n`, end mark at `n + 1`.

A text with pieces `P_1 ... P_r` matches the phrase exactly when one of these holds:

**(I) Inside one piece.** The phrase query of today, on `p_text`, matches `P_i`.

**(II) Across one border.** For some `k` from 1 to `L - 1` and some `i < r`:
- `P_i` matches the phrase query **left(k)**: the words with `o_j < k` at their offsets, and the end mark at offset `k`;
- `P_(i+1)` matches the phrase query **right(k)**: the start mark at offset 0, and each word with `o_j >= k` at offset `o_j - k + 1`.

**(III) Across more borders.** `P_i` matches left(k); then one or more pieces that lie wholly inside the phrase: each matches "start mark, its words of the phrase at their offsets, end mark", with the two marks exactly its number of positions plus 1 apart; then the next piece matches right(k') for the offset `k'` where it starts.

**Proof.** Let the text have positions `0 .. N - 1`, and let piece `P_i` hold the positions from `s_i` to `s_i + n_i - 1` (C1).
- *If the text matches at position `x`:* the phrase covers the positions `x` to `x + L - 1`. Let `P_a` hold `x` and `P_b` hold `x + L - 1`. If `a = b`, the phrase is inside `P_a`: (I). If `b = a + 1`, let `k = s_b - x`; then `1 <= k <= L - 1`; the words with offset under `k` are in `P_a` and the last position of `P_a` is at offset `k - 1`, so the end mark is at offset `k`: left(k). The words with offset `k` or more are in `P_b`, which starts at offset `k`, so the start mark is at offset `k - 1`: right(k). That is (II). If `b > a + 1`, the pieces between `a` and `b` lie wholly inside the phrase: (III).
- *If (I), (II) or (III) holds:* each query fixes words of the phrase at positions of one piece, relative to a mark. By C1 those are positions of the text, and the pieces are neighbours in the recipe, so the positions follow each other with no gap and no overlap. So every word of the phrase is at its offset in the text.

The words of a query are never the marks. So a phrase query of kind (I) can match only at the positions 1 to `n`: it never "sees" a mark.

**How far (III) is needed.** A piece between two others has 8 positions or more (C2). The left part and the right part have 1 or more. So (III) needs a phrase of 10 positions or more. **A phrase of up to 9 positions is exact with (I) and (II) alone.**

For a longer phrase: a middle piece holds, from its first position on, 8 positions of the phrase in a row. For each offset `s` from 1 to `L - 9`: the phrase query "start mark, then the words of offsets `s` to `s + 7`" finds the pieces that could start there. For each of them (few: 8 words in a row at the start of a piece), the query with the end mark at "its number of positions plus 1" says whether it lies wholly inside; the number of positions of a piece is the position of its end mark minus 1, read from the index. Then the chain is checked in the recipe. That is `L - 9` more queries for a long phrase, each led by 8 words in a row.

**Edge cases.**

| Case | What happens |
|---|---|
| A piece of one word | Only as the last piece of a text (C2). It can be the right side of (II) with `k = L - 1`. It is never a middle piece |
| The same piece twice in a row | The recipe has two runs with the same number. (II) asks: does this piece match left(k), does it match right(k), and is there a place in the recipe where it follows itself. Step 2 tests neighbours across two runs |
| A phrase longer than a piece | (III) |
| Pair scripts (Thai, Korean, ...) | The words overlap in bytes (`ภา`, `าษ`, `ษา`), but each has a position of its own. A cut is never inside a run of pair characters (2.1), so C1 holds, and the rule speaks about positions only |
| A JSON escape before a word (`\nRefund`: two words at one position) | A cut is never right after a backslash. Both words are at one position of one piece. A query with two words at one offset works as today |
| A long word that is dropped, at a border | It has a position. The end mark comes after it. A phrase "a, gap, b" over that border matches left(2) = `a` at 0, end mark at 2 |
| A phrase from `input` into `output` | Never matches, as today: (II) needs neighbours in one recipe |
| A text with pieces whose last part has no word | That part is end bytes: no piece, no position |
| An inline text | The phrase query of today on the span |

**Work.** Section 3.9. In short: 1 query for (I) and up to `2 (L - 1)` for (II), against 2 today (one per field). Each is led by its rarest word. To keep the border queries cheap: for each `k`, run first the side that holds the rarest word of the phrase; if it finds nothing, the other side is not run; if it finds pieces, the other side is run only inside their traces (a set of `p_trace` terms next to the phrase). Without that, left(1) of "the refund policy" would read every place of "the" in every piece.

### 3.5 `contains` and `prefix`

Today (`contains.rs`, D48): one word is a `RegexQuery` on the word list of each segment; several words are a `RegexPhraseQuery`, where the first word may be the end of a longer word and the last the start of one.

- **One word**: the same `RegexQuery` on `p_text`. A word is never cut, so it is inside one piece. Exact.
- **Several words**: (I), (II) and (III) as for a phrase, with `RegexPhraseQuery` in place of `PhraseQuery`. The mark of a border query is a pattern that matches only the mark.
- **The limit of 16,384 words** (`MAX_WORDS`): it is a limit per segment and query, on the words that the patterns match in the word list of that segment. The answer of a query that stays under the limit is exact. Whether a query hits the limit can differ from today: the word list of a segment now has the words of its pieces, and a piece can be in an older segment than the span that uses it. Today the limit already depends on how segments were merged. The test `inside_a_word_limit` must still pass; a border query adds the mark (1 word) to the count.

### 3.6 `errorText`

No change. The error message is short and is not cut: the field `error` of the span, as today (D52).

### 3.7 With other conditions, and the trace joins

| Query | How it runs | Same answer? |
|---|---|---|
| Text and `kind`, `model`, time, attributes, in one span | `BooleanQuery` of `PieceJoin` and the term queries of today | Yes: `PieceJoin` gives spans |
| `not` of a text | `MustNot` of `PieceJoin`, taken from "all spans" (now `doc_type = 0`, not `AllQuery`) | Yes |
| `or` of filters with text | `BooleanQuery::union`, as today | Yes |
| `anySpan` with text (`find_traces`) | `Plan::Spans`: run the span query, collect `trace_num` in a bit set (D18), as today | Yes |
| `root` with text | `root_join` over the span query, as today | Yes |
| `filter.not.anySpan` with text | `Plan::Not`, as today | Yes |
| A count | `Count` over the query. A lone word is no longer "one number from the word list": it runs both steps | Yes |
| A list sorted by time, with a cursor | `TopByTime` over the query. The collector, the early stop and the cursor are as today | Yes |
| An aggregate with a text filter | `GroupSum` over the query. The saved sums never answered a text filter (`sums_answer`) | Yes |
| `export`, `delete_traces` with a filter | They take the query of `build` | Yes |

Later (step 4), a short way for `anySpan` with one word and nothing else: the traces of the pieces that match are the answer, with no step 2. It is exact because a live piece always has a live span that uses it (section 5.5). It does not hold for several words (they can be in two spans) or for a border.

### 3.8 Previews and full reads

- `trace_texts` (D33) reads the root span's stored document and takes the first `n` characters. New: when the text is in pieces, it reads the first pieces of the recipe until it has `n` characters. One more doc store block per row at least.
- F46 measured that a list with previews is 17 to 25 times slower with 1 MB blocks, because each row unpacks a block. With pieces each row unpacks two. So the rule of D69 stays: blocks stay at 16 KB until previews come from somewhere else (ANU-71). The size table has a column for that.
- `get_span` reads the span and its pieces: 1 block plus the blocks of its pieces. Pieces made by one span follow each other in the doc store; pieces of a long history are spread over the blocks of the earlier calls.
- `get_trace` reads each different piece once. On `heavy` that is 26% of the bytes it unpacks today.

### 3.9 What it costs, counted

**Estimate from counts. No time was measured.** The counts are for pieces of 1 KB, scope "trace and hour" (`fan_out` in `/tmp/anu72/out/*.json`). The words: the benchmark needles (Q1 rare word, Q2 common word, Q3 the words of the phrase) and words by how common they are in the first 3,000 spans of each file.

- **Today**: the spans that have the word. One list entry each. (A count of a lone word reads no list today when the segment has no deletes.)
- **Step 1**: the different pieces that have the word. One list entry and two column reads each.
- **Step 2**: the traces that have such a piece (one look-up each, or one pass), and all spans of those traces (one recipe test each).

| Data set, word | Today: spans | Step 1: pieces | Step 2: traces | Step 2: spans tested |
|---|---|---|---|---|
| `heavy`, rare needle (Q1) | 39 | 10 | 10 | 148 |
| `heavy`, common needle (Q2) | 4,812 | 1,256 | 1,117 | 17,532 |
| `heavy`, a word of the phrase (Q3) | 210 | 46 | 46 | 757 |
| `heavy`, a word in 5% of the spans | 6,741 | 1,773 | 1,440 | 22,826 |
| `heavy`, a word in 55% of the spans | 70,020 | 49,105 | 8,771 | 124,586 |
| `heavy`, a word in every span | 126,501 | 886,114 | 9,000 | 126,502 |
| `real-swe-smith`, rare needle | 21 | 13 | 10 | 947 |
| `real-swe-smith`, common needle | 5,052 | 2,497 | 1,659 | 122,913 |
| `real-swe-smith`, `600` (in 1.6% of the spans) | 5,465 | 3,307 | 1,631 | 111,949 |
| `real-swe-smith`, `py` (in 95%) | 325,330 | 342,046 | 6,026 | 341,370 |
| `real-wildchat`, common needle | 3,651 | 2,844 | 2,760 | 18,925 |
| `real-wildchat`, `as` (in 31%) | 139,731 | 187,291 | 51,363 | 201,865 |
| `small`, common needle | 20,054 | 10,118 | 6,449 | 66,885 |
| full history, rare needle | 295 | 24 | 14 | 1,257 |
| full history, common needle | 51,719 | 4,583 | 2,404 | 169,545 |
| full history, `py` (in 99%) | 336,837 | 452,735 | 6,026 | 341,370 |

What the counts say:

1. **Step 1 reads fewer entries than today for most words** (0.1 to 0.8 times), because a repeat is in the list once. On full history: 10 times fewer.
2. **A word that is in almost every piece is the bad case.** A span of 37 KB has the word once in its list today; its 30 pieces have it 30 times. `heavy`, a word in every span: 7 times more entries. Real data: 1.05 to 1.35 times.
3. **Step 2 tests more spans than the answer has**: every span of a trace that has one matching piece. 3.6 times the answer on `heavy` (Q2), 5 times on chat data, 24 times on real coding traces (long traces: 57 spans; the word is in the text of 1 or 2 of them). On full history 3.3 times.
4. So in counted steps (list entries plus recipe tests), against the list entries of today: 4 to 8 times on `heavy`, `small`, chat data and full history, for a rare word, for the Q2 word and for a word in every span; and 25 to 46 times on real coding traces, where traces are long. For a rare word that is still under 1,300 steps in all. A look-up per trace and a recipe test are not the same work as a list entry. **Times must be measured (step 3).**
5. For scale, measured today (`results/TABLES.md`, `heavy`): Q2 takes 0.58 ms in Magpie, 9.76 ms in Quickwit, 31.9 ms in ClickHouse with a text index, 1,190 ms in OpenObserve.

Where it gets slower, in words:
- A count of one word with nothing else: from "no list read" to both steps. The largest relative change.
- A count, a sum or a list of a word that is in thousands of traces, over the whole store: step 2 looks at every span of those traces.
- A phrase: up to `2 (L - 1)` border queries more. With "the rare side first", most of them end after one look-up.
- A list with previews, `get_span`: one or more blocks more per row.

Where it gets faster (estimate, not measured): a word or a phrase on text with many repeats (fewer entries, fewer positions), `get_trace` and `export` of traces with repeats (fewer bytes to unpack), and the load (section 4.5).

**Why not the sketch's way** (an indexed recipe, one term per piece, a list "piece to spans"): it needs one dictionary look-up per matching piece, where this design needs one per matching trace. The Q2 word on real coding traces: 2,497 look-ups against 1,659; a word in 55% of `heavy`: 49,105 against 8,771. And its lists hold one entry for each piece that a recipe names: 12.1 M on full history, against 6.5 M runs here. The column `uses` in the result files is that count.

## 4. Writes

### 4.1 The path

```
caller thread                         write log         writer thread (one per store)
-------------                         ---------         -----------------------------
validate, settle the cost (D51)
cut by content, hash each piece  -->  the whole span -> number the trace (D18)
(no store state needed)               as JSON, as        find each piece in the table of the trace and hour
                                      today (D25)        fix the piece after a known end piece (2.1, rule 2)
                                                         new piece: add a piece document
                                                         add the span document with its recipe columns
                                                         commit: traces/ first, then spans (D17), as today
```

- The write log does not change: a record holds the whole span with its full text. A replay cuts again. The numbers of the pieces of a replay can differ from those of the run that crashed; that run's pieces were never committed, so nothing refers to them.
- The cut by content and the hash need only the text, so they run on the caller's thread, in parallel for many callers (today `prepare_spans` builds the Tantivy document there). The writer thread does what needs the trace: the look-ups and the numbers.
- A span and its new pieces are added in one `apply` call. A commit runs only between two calls. So a commit never holds a span without its pieces.

### 4.2 Where repeats are found

The writer keeps, for each trace it has in memory (`Facts`, in `pending` or in the `FactCache`), and for each hour:

| Table | Key | Value | For |
|---|---|---|---|
| pieces | hash of the piece, 128 bits | `p_ord`, "may stand in the middle" (ends at a safe border and has 8 positions), how many live spans use it (filled when first needed, 4.3) | "is this piece known" |
| end pieces | the first 16 bytes | length, hash | rule 2 of section 2.1 |

- **Rule S1 (scope).** A span uses a piece only if the piece is of its trace and the piece's `started_at` is in the hour of the span's `started_at`. The table is per hour, so the writer cannot break it.
- **Size.** About 50 bytes per piece of a trace in memory (16 hash, 4 number, 4 count, flags, table overhead; not measured). `heavy`: 117 pieces per trace, about 6 KB per trace, next to about 6 KB of span facts today (14 spans at 450 bytes, `cache_memory` test). Full history: 131 pieces and 57 spans per trace: about 6.5 KB next to 26 KB.
- **Bound.** The tables live and die with the `Facts` of their trace. `trace_cache_spans` counts a piece as a tenth of a span.
- **A miss** (a span comes for a trace that left the cache, or after a restart): the writer reads the pieces of that trace and hour from the index, their `p_ord` and their text, and hashes the text again. If that is more than a limit (4 MB of text), it does not read them: the new span then stores its pieces again. A miss never gives a wrong text. It costs a read, or space.
- **New numbers after a miss**: the highest `p_ord` of the live pieces of the trace (one term look-up, one column), plus 1.

No hash is stored. A stored hash would cost 16 bytes per piece that do not compress (about 2% of the store on `heavy` and 3% on full history, estimate from the piece counts and the totals of section 8) and would be read only on a miss. If misses show up in the live test, a 64-bit hash column (8 bytes) plus a check of the bytes on the first hit is the next thing to try (section 11, question 4).

### 4.3 An upsert

Today (`Writer::apply`): an `upsert` deletes the old version of the span with a query (trace id and span id) and adds the new one (D14, D55).

New: the new version is cut against the table of its trace and hour, so it uses the pieces of the old version again where the text is the same (a span written at its start and again at its end has the same input).

The pieces that only the old version used must go, in the same commit:
- The writer needs "how many live spans of this trace use this piece". It builds these counts the first time a span with a recipe is replaced in a trace: the recipes of the trace's committed spans (two columns per span, read through the term `p_trace`), minus the replaced versions, plus the spans written since the last commit. From then on it moves them with each span that comes and goes.
- At commit time, each piece with count 0 gets a delete (the term `p_trace` and its `p_ord`). A piece that a later span of the same commit takes again is back above 0 and stays.
- The counts are in memory only. After a crash or a miss they are built again from the committed recipes. **A count is never stored, so it cannot be wrong after a crash.**

`write` (no look for an old version) never needs the counts.

### 4.4 What else reads text in the writer

Checked in the code:
- The summary of a trace (`trace.rs`, `Running`, `SpanFact`): no text. Nothing changes.
- The saved sums (`rollup.rs`) and the session rows (`session.rs`): no text.
- The commit size (`max_queued_bytes`, D22: text plus 512 bytes per span): must count the bytes of the new pieces and the inline text, not the full text. The index holds only those.
- The merge limit (D23, D42: `final_segment_bytes` divided by the average text bytes per span, kept in the commit payload): must become "per document", with the new bytes: spans and pieces are both documents. Else a segment would count as finished long before it holds `final_segment_bytes`.
- D55 (no delete for an `upsert` of a span of a new trace): unchanged. A new trace has no piece in the index either.

### 4.5 Work and memory per span

| | Today | With pieces |
|---|---|---|
| Tokenize and index | all text | new pieces only: 26% of the text on `heavy`, 53% on `small`, 66% on real coding traces, 82% on chat data, 6% on full history (counted) |
| Extra | | one pass of the tokenizer and of the gear hash over all text, a 128-bit hash over all text |
| Index writer memory | all text | new pieces only |
| Writer tables | 450 bytes per span | plus about 50 bytes per piece |

Not measured. The expectation: a faster load where text repeats, a slower one where it does not (chat data). Step 3 times both.

## 5. Deletes, drops, purge, crash, merges

### 5.1 The four ways a piece goes

| What | How the piece goes | New code |
|---|---|---|
| `delete_traces` (by user, session, ids, filter; D46) | `ByNum`: every document with a trace number of the set. Pieces have the number | none |
| `delete_trace` (one trace by id; in a normal commit) | Today: `delete_term(trace_id)`. Pieces have no trace id | a few lines: get the number of the trace (`Writer::number`), then also `delete_term(p_trace = number)` |
| `drop_before` (retention; D40) | The delete query `started_at < cutoff`. Pieces have the time of their spans | none |
| `upsert` of a span whose old text had pieces that nothing else uses | Section 4.3 | yes |

### 5.2 A drop, and the scope that keeps it true

`drop_before` removes every **span** that started before the cutoff, not every trace: a trace that crosses the cutoff keeps its later spans (`drop_inner`: "traces_cut").

So a piece must go exactly when all its spans go. Rule S1 gives that: all spans of a piece start in one hour, the cutoff is a whole hour (`whole_hour`), so they are all before it or all after it, and the piece has a time of that hour.

This is why the hour is in the scope. With "one trace" alone, a later span of a cut trace could name a piece that the drop removed.

What the scope gives up, counted (pieces of 1 KB; share of the text in pieces that is a repeat):

| Scope | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | full history |
|---|---|---|---|---|---|
| **One trace and one hour** (this design) | 74.4% | 47.4% | 34.1% | 18.3% | 93.6% |
| One trace | 74.5% | 47.4% | 34.1% | 18.9% | 93.7% |
| One hour, all traces (the sketch) | 74.4% | 47.4% | 35.0% | 21.9% | 93.7% |
| One day, all traces | 74.5% | 47.4% | 38.3% | 24.1% | 94.0% |
| The whole store | 74.5% | 47.4% | 52.3% | 24.9% | 95.0% |

- The hour costs almost nothing against "one trace": traces are short. Chat data has real times and conversations that go on for hours: 0.6 points.
- **"All traces" is where the difference is: 18 points on real coding traces between this design and the whole store.**
- **A limit of this measurement:** the times of `heavy`, `small` and `real-swe-smith` are made up (a random start in 30 days, `bench/gen.mjs` and `bench/real/convert.mjs`): 8 traces per hour on swe-smith. So "one hour, all traces" cannot be judged on these files. Real traffic has many more traces per hour, and its number lies between 34% and 52%. Only chat data has real times: 21.9% against 18.3%.
- "The same segment" was not measured. A finished segment holds hours to days of data, so "one day" is the closest row.

The 18 points are not a reason to share between traces now. They are a reason for a later step with real traffic (section 10, step 6, and section 6).

### 5.3 A privacy delete and the purge

- A delete removes whole traces (D46). Every piece belongs to one trace. So "does another user still need this piece" is never asked.
- `purge_deleted` (D47, D56) writes again every segment that has dead documents. A dead piece is a dead document. Its text, its words in the word list and its places leave the files with the same merge.
- F37 and F41 are the tests: `the_bytes_are_gone_after_a_purge` (`tests/delete.rs`) searches the files for a secret. New cases: the secret is in a long text (so in a piece); the secret is at a border (so in two pieces); the secret was in a text that an `upsert` replaced (so its piece went by section 4.3). The rule for test secrets holds: no four letters twice (AGENTS.md).

### 5.4 A crash

- **Between two store commits**: the write log is applied again (D15). Pieces are made again.
- **Between the two index commits of one store commit** (traces/ yes, spans no): `repair` takes the traces commit back, or finishes a drop or a delete. The span index is at its last commit, with its spans and their pieces: one Tantivy commit, all or nothing. The traces index holds nothing about pieces. **So `repair` needs no change**, and `finish_drop` and `finish_delete` remove pieces with the queries they have (5.1).
- **During a merge or a purge**: Tantivy's rules, as today.

The crash test (`magpie-stress crash`) must run with pieces on, with spans that have long texts with repeats, and with upserts that change a text.

### 5.5 The two facts, and why they hold

**Fact 1: a live span never loses a piece.** A piece is deleted in three ways only:
1. With its trace (`ByNum`, or the `p_trace` term): every span of the trace is deleted by the same commit of the same index.
2. With its hour (`started_at < cutoff`): every span that uses it starts in that hour (S1), so the same query deletes them.
3. With count 0 (4.3): the count is made from the recipes of all live spans of the trace. This is the only way that depends on a computation, so it has a check of its own: before the delete of a piece is given to Tantivy, the writer looks for the piece's number in the recipes it counted. A hit stops the commit with an error.

**Fact 2: a live piece always has a live span.** A piece is made only together with a span that names it. It loses its last span by one of the three ways above, and each removes the piece in the same commit.

The model test checks both after every commit and after every reopen, from the outside: every text reads back equal to what was written, and a new test-only call lists the pieces that no recipe names (it must be empty).

A piece with no span would be wrong in two ways: its text would stay on disk after its span was replaced, and the short way for trace queries (3.7) would give a trace too many. It would not make a span query wrong: step 2 only ever finds spans.

### 5.6 Merges

- A merge copies documents. Pieces and recipes hold numbers of the store (`trace_num`, `p_ord`), never document numbers of a segment. So a merge changes nothing that a recipe says.
- A span and a piece it uses can be in two segments. Both steps of a query work across segments.
- The merge rule (D35, D56) counts documents and reads `started_at`. Pieces have both. "A third of the segment is dead" now counts spans and pieces alike. A piece is bigger than a span document, so the rule can fire late in bytes; `magpie-scale delete` on a 10 M store must be read again (AGENTS.md).
- `magpie-scale segments`: "segments that cover one moment" must stay 1.0.

## 6. Sharing and privacy

- **Stores.** A tenant is one store (D30). A table of pieces lives in one writer of one store. Nothing can cross.
- **Inside a store.** A piece belongs to one trace. A trace is deleted whole. So a piece is never shared between two things that can be deleted apart, and a delete of user A can never leave or take text of user B. (A trace with spans of two users is deleted for either of them today.)
- **What a shared piece could leak:** nothing, because none is shared between traces. With sharing between traces (step 6) these would be new: the bytes of a repeat of two users in one document; a piece that must outlive the delete of one of its users; and a hash that an attacker can aim at.
- **The hash.** 128 bits of a cryptographic hash (SHA-256 or BLAKE3, cut to 128 bits). The bytes are not compared: the old piece is on disk, not in memory, and a compare would read a block for each repeat, which is most pieces. With a table of one trace and hour, two different pieces with one hash can only be two texts of the same trace: a span would read text of another span of its own trace. By accident that takes about 2^64 pieces in one trace. On purpose it needs a broken hash, and it can only harm the sender's own trace. A fast hash that is not cryptographic (XXH3) would be enough for that. The cryptographic one is chosen so that step 6 does not need a format change or a new argument. It is a new dependency of the core crate (`sha2` or `blake3`; `Cargo.lock` has neither today, only `ring` through the server).

## 7. S3 mode and read-only stores

- **Uploads** (`crates/s3`, D61 to D65): the writer uploads the files of each commit point. Pieces are in the same segment files. No new file kind, no change of the manifest, of the lease or of the cleanup.
- **A reader's cold open**: the same files per segment. The schema in `meta.json` grows by 6 fields (it is about 24 KB today).
- **The range cache**: a text query reads the word list, the span lists and the places of `p_text` where it read those of `input` and `output`, and the columns `trace_num`, `p_ord`, `r_in`, `r_out`. A read of one span reads more ranges of the doc store file: one per block of its pieces. On a cold store that is more requests per span read; not measured.
- **Read-only stores** (D26): two indexes at one commit, as today. A read-only store never cuts and has no table.
- The S3 writer has its files on local disk, so a table miss reads local files.

## 8. Sizes

### 8.1 The method

Measured parts, from `results/disk-parts-<data>.json` (today) and `results/disk-parts-<data>-zstd9-b1048576.json` (settings only): the doc store, the span lists and the places of `input` and `output`, and "the rest" (word lists, columns, fieldnorms, the traces index).

Counted, from `/tmp/anu72/out/<data>.json` (rule `1k`, scope "trace and hour"): the different pieces, their bytes after zstd in blocks of their own (as the doc store compresses), their words (positions and list entries), the runs, the text that stays inline.

**Estimate** = sum of:

| Part | How |
|---|---|
| Pieces, stored | the counted zstd bytes of the piece text (zstd 3 with 16 KB blocks, or zstd 9 with 1 MB blocks) |
| Pieces, span lists | counted list entries of the pieces x the measured bytes per entry of today's store of that data set |
| Pieces, places | counted positions of the pieces x the measured bytes per position |
| Recipes | 5 bytes per run + 2 bytes per recipe + half of the end bytes (assumed) |
| Piece documents | 20 bytes per piece (assumed: doc store entry, 3 columns, 4 short list entries, the two marks) |
| Span documents and inline text | measured doc store minus the counted zstd bytes of all text, plus the inline share of the text and of its index |
| The rest | measured, as it is |

Bytes per list entry and per position, measured (lists and places of `input` and `output` over their entries and positions): `heavy` 1.40 and 1.70; `small` 1.79 and 1.06; `real-swe-smith` 1.69 and 1.31; `real-wildchat` 1.99 and 1.25.

**What can be wrong in the estimate:** a piece is a smaller document than a span, so the bytes per entry can differ; the 20 and the 5 bytes are assumptions; the word counts come from a short copy of the word rules (0.2% off the store's counts on swe-smith); the real cutter uses the real tokenizer. I would not trust the totals closer than 2 points of raw. Step 1 replaces the estimate with measured bytes.

For "full history" no store exists. Its "today" and "settings only" are estimates too: the counted zstd bytes of all text, the counted words with the bytes per entry of swe-smith as recorded, and the same rest. Raw is the file size with the text replaced: 12,035 MB.

### 8.2 The parts, in percent of raw

Blocks as today (zstd 3, 16 KB):

| Part | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | full history |
|---|---|---|---|---|---|
| **Today, total** | **72.2** measured | **54.2** measured | **43.8** measured | **73.2** measured | **41.3** estimate |
| Pieces, stored | 11.6 | 11.7 | 12.0 | 24.8 | 1.3 |
| Pieces, span lists | 3.6 | 6.9 | 6.0 | 12.6 | 0.7 |
| Pieces, places | 4.6 | 4.1 | 9.6 | 13.7 | 1.1 |
| Recipes | 0.1 | 0.8 | 0.3 | 0.4 | 0.3 |
| Piece documents | 0.4 | 1.7 | 1.1 | 1.8 | 0.1 |
| Span documents and inline text | 1.2 | 10.2 | 3.9 | 6.7 | 0.4 |
| The rest | 0.5 | 8.0 | 3.0 | 10.5 | 0.3 |
| **With pieces, total (estimate)** | **22.0** | **43.5** | **35.9** | **70.5** | **4.2** |

With zstd 9 and 1 MB blocks:

| Part | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | full history |
|---|---|---|---|---|---|
| **Settings only, total** | **41.8** measured | **45.7** measured | **33.2** measured | **63.1** measured | **23.3** estimate |
| of it: stored / span lists / places / rest | 11.6 / 11.7 / 18.0 / 0.5 | 14.7 / 14.3 / 8.8 / 8.0 | 8.2 / 7.1 / 14.9 / 3.0 | 21.7 / 13.7 / 17.3 / 10.5 | 2.3 / 3.4 / 17.3 / 0.3 |
| Pieces, stored | 8.1 | 8.7 | 6.5 | 17.6 | 0.7 |
| Pieces, span lists | 3.6 | 6.9 | 6.0 | 12.6 | 0.7 |
| Pieces, places | 4.6 | 4.1 | 9.6 | 13.7 | 1.1 |
| Recipes | 0.1 | 0.8 | 0.3 | 0.4 | 0.3 |
| Piece documents | 0.4 | 1.7 | 1.1 | 1.8 | 0.1 |
| Span documents and inline text | 0.5 | 7.1 | 2.2 | 5.1 | 0.2 |
| The rest | 0.5 | 8.0 | 3.0 | 10.5 | 0.3 |
| **With pieces, total (estimate)** | **17.8** | **37.4** | **28.7** | **61.7** | **3.4** |

(The source of every cell: `/tmp/anu72/est.mjs`, output `/tmp/anu72/out/estimates.json`.)

Three things to read from the tables:

1. **Pieces make small blocks cheap.** `heavy`: the stored text is 42% of raw with 16 KB blocks today, and 11.6% as pieces with the same 16 KB blocks. That is the size that "settings only" gets with 1 MB blocks, without the 17 to 25 times slower list with previews (F46). So the first three columns of the summary need no change of the block size.
2. **With big blocks, the gain is in the index, not in the stored text.** `real-swe-smith` with 1 MB blocks: the doc store is 8.2% of raw without pieces, and pieces plus span documents are about as much; the lists and places go from 22.0% to 15.6%.
3. **The span lists shrink less than the places.** A span has a word once in its list however often it uses it; the pieces of the span have it once each. `real-swe-smith`: places 14.9 to 9.6, lists 7.1 to 6.0.

### 8.3 The floor, and what would go under it

With pieces, zstd 9 and 1 MB blocks, the store is: the stored pieces (about 45% of it on `heavy`), their span lists (20%), their places (26%), and everything else (9%).

| To go lower | Gives (estimate) | Costs |
|---|---|---|
| No positions and no counts on pieces; a phrase checks the text of the pieces that have all its words | `heavy` 0.18 to about 0.13; `real-swe-smith` 0.29 to about 0.17; full history 0.034 to about 0.020. Method: places to 0, lists x the measured ratio "words only / words with counts" of `results/disk-index-options-*.json` (0.82 on `heavy`, 0.65 on swe-smith) | A phrase reads and tokenizes each candidate piece. With pieces a candidate is 1 KB, not a span of 37 KB, so this is far cheaper than the same idea on spans. A phrase of common words is slow. A store option, or for old data only |
| Pieces shared by all traces of an hour (step 6) | `real-swe-smith`: down to about 0.22 if every repeat of the store is found (the row "the whole store" of 5.2, same method). Nothing on `heavy`, almost nothing on full history | Section 6: a check of users on each delete, a second way of the join |
| One long compression window over the pieces | The stored pieces of swe-smith: 77 MB in 1 MB blocks; all its text as one zstd stream with a 2 GB window is 46 MB at level 9 and 35 MB at level 19 (`/tmp/anu72/out/whole-stream.txt`). About 3 points on that data set | Own files outside the doc store (option C of 1.1), or blocks too big to read one span from |
| Smaller recipes on full history (a recipe that starts with "the recipe of that span") | up to 0.3 points of 3.4 | Reads follow a chain; an upsert of the span named breaks it |

## 9. Alternatives, and why not

### 9.1 A words-only index, and a check of the text

Drop the places and the counts for all text; a phrase reads the stored text of each span that has all its words.

- Size, with zstd 9 and 1 MB blocks. An estimate from measured parts: `results/disk-index-options-*.json` gives the bytes of the lists with and without places, for the text of each store indexed again into one segment. `heavy`: 0.418 minus (528 + 844 - 435 MB) = **0.22**. `real-swe-smith`: 0.332 minus (85 + 178 - 55 MB) = **0.16**. `real-wildchat`: **0.42**. `small`: **0.36**.
- On real data without repeats in a trace this is **smaller than pieces** (0.16 against 0.29 on swe-smith). On full history it is larger (0.048 against 0.034, estimate), because the lists still have every span.
- Why not: the product promises phrase search in milliseconds (PLAN.md, goal 1). A phrase would unpack and tokenize each candidate span: 37 KB each on `heavy`, from 1 MB blocks. OpenObserve works this way and takes 284 ms for Q3 on `heavy`, where Magpie takes 0.03 ms (`results/TABLES.md`). F46 decided the same.
- What to keep from it: the first row of 8.3. Pieces first, then this on top as an option, is smaller than either alone.

### 9.2 Sharing whole messages (NightsWatchDB's way)

- A piece is a whole message. Needs the message borders. The store gets a string; `magpie-server` writes messages as lines of text (`genai.rs`, `input_text`). So the core would need a parser per format, or a new field of the public `Span`.
- Counted with "a whole text is a piece" (`results/disk-repeats-*.json`): 1.6% repeats on `heavy`, 2.5% inside a trace on swe-smith. Real message borders would find more on full history, but a tool output that is read again with one line changed is a new message: content cuts find 72% on `heavy` where whole texts find 1.6%.
- Their index has no positions and no phrase across pieces (`docs/market/6-disk-space.md`).
- No.

### 9.3 A delta against the span before it in the trace

- Stores "the same as that span, plus this". The stored text gets about the gain of 9.4 with one window per trace. The index gets nothing: each span is still indexed whole.
- A read follows a chain of spans. A delete or an upsert of a span in the chain must write the later ones again.
- No. Pieces are a delta with no chain.

### 9.4 The simple way: bigger blocks, or a long zstd window, with the spans of a trace together

**Measured** (bytes of all text after zstd, MB; `/tmp/anu72/out/*.json`, `simple_alternative`; the spans of a trace are together in each file):

| All text compressed as | `heavy` | `small` | `real-swe-smith` | `real-wildchat` | full history |
|---|---|---|---|---|---|
| zstd 3, 16 KB blocks (today) | 1,949 | 193 | 192 | 250 | 2,420 |
| zstd 9, 1 MB blocks ("settings only") | 534 | 125 | 84 | 170 | 267 |
| zstd 9, 4 MB blocks | 431 | 116 | 76 | 157 | 135 |
| zstd 9, 16 MB blocks, long-range mode | 393 | 114 | 71 | 151 | 102 |
| zstd 9, one frame per trace, long-range mode, 128 MB window | 459 | 162 | 98 | 211 | 108 |
| The whole file as one stream, 2 GB window, level 9 / level 19 | not run | not run | 46 / 35 | 149 / 122 | not run |
| **For comparison: the pieces only**, zstd 3 and 16 KB / zstd 9 and 1 MB | 552 / 384 | 133 / 99 | 143 / 77 | 223 / 158 | 161 / 81 |

**Said plainly: for the stored text, the simple way gets most of the gain, and on real coding traces all of it.** 16 MB blocks with long-range mode store the text of `heavy` in 393 MB; pieces in 1 MB blocks need 384 MB. On swe-smith the simple way is smaller (71 against 77 MB), because a big window also finds the repeats between traces.

Why it is not the design:

1. **It leaves the index.** The span lists and the places are 29.7% of raw on `heavy`, 22.0% on swe-smith and (estimate) 20.6% on full history, and no compression setting touches them. Whole store with 16 MB blocks: `heavy` 0.418 to about **0.39**; `real-swe-smith` 0.332 to about **0.32**; full history 0.23 to about **0.22** (estimate: "settings only" minus the bytes the table saves). Pieces: 0.18, 0.29, 0.034.
2. **It pays with reads.** A read of one span unpacks its block. With 1 MB blocks a list with previews is 17 to 25 times slower (F46, measured); 16 MB blocks were not tried, for that reason. A frame per trace needs the spans of a trace next to each other in the file, and live traffic writes them minutes apart.
3. One frame per trace is worse than 16 MB blocks on all five data sets, and worse than 1 MB blocks on three: text also repeats between traces that are neighbours.

What to keep from it: the block size is still a lever after pieces (the two columns of every table), and D69 already made it an option.

### 9.5 Pieces outside Tantivy

Option C of section 1.1. Own files for the piece text would allow one long window (the "whole file" row above: 35 to 46 MB on swe-smith against 77). It would need its own crash rules, merges, purge and S3 upload. PLAN.md: "A separate blob store for big spans: not building". Not now; it is the third row of 8.3.

### 9.6 The sketch as it was: one tier per hour, an indexed recipe

Covered in the table of the summary and in 3.9. In short: a look-up per piece in every query, a check of users for every piece of every delete, and a hash that must hold against an attacker from the first day.

## 10. The build plan

Each step ships alone. A step is done when its tests pass, the 8 benchmark checks pass, and what it says must be timed was timed on a quiet machine on AC power (AGENTS.md, rule 2).

**Step 1. Measure it for real.** (One day. No change of the store.)
- What: `magpie-bench pieces <spans.ndjson> <out.json> [full-history]`. The cutter of section 2 with the store's tokenizer. It builds a throw-away Tantivy index: piece documents (`p_text` stored and indexed, with the marks), span documents with recipe columns and the other fields. It reports bytes by part with the code of `disk.rs` (`parts`). Result files `results/pieces-size-<data>.json`.
- Proves: the sizes of section 8, measured. That a number column keeps the order of its values after a merge (1.3). The real count of pieces, runs and words.
- Tests: for random texts in every script of `tests/languages.rs`: the pieces and the end bytes put together are the text; the words and positions of the pieces are those of the text (C1); C2 holds. Planted bugs: a cut inside a run of pair characters, a cut after a backslash, a cut that counts 7 words as 8.
- Timed: nothing.
- **Stop if:** `heavy` is above 0.26 with today's blocks, or full history is above 0.06, or `real-swe-smith` is not smaller than "settings only". Then pieces do not pay for their risk: keep D69 and look at 9.1 for old data.

**Step 2. The format with nothing in it.**
- What: schema 9: the new fields, no fieldnorms on number fields, `doc_type` 6. The tokenizer `magpie_piece`. The four readers of section 1.6 ask for spans. The writer does not cut yet: every text is inline.
- Proves: the new schema costs nothing when it is not used; the smaller fieldnorms file (9 bytes per span, measured by `disk::parts`).
- Tests: all of today's. One new: a store that holds a hand-made piece document gives the same counts, lists and sums as without it. Planted bug: take the `doc_type` condition out of `build`; the test must fail.
- Timed: `bench/magpie/run.sh small zstd` and `heavy zstd`, back to back with `main`.
- **Stop if:** any query is slower by more than 5% (the cost of the new condition). Then the condition goes only on the queries that need it.

**Step 3. Pieces on, behind `Options::pieces`.**
- What: the cutter on the write path, the tables, the upsert rule, the read path (`get_trace`, `get_span`, `export`, previews), `PieceJoin` for every text kind with the simple forms: step 1 for the whole store, step 2 as a pass over the column. `delete_trace` deletes by `p_trace`. The commit size and the merge limit count new bytes.
- Proves: the same answers as today for every query, the two facts of 5.5, deletes that remove the bytes.
- Tests:
  - `tests/model.rs` with pieces on. The answers need no change: they are those of today. The generator must make: long texts; texts that start with an earlier text of the trace; the same block twice in a row; a phrase that ends at a border, starts at one and crosses one; a phrase of 10 words and more over three pieces; texts in pair scripts and Han next to a border; upserts that change the middle of a long text; a trace over two hours; a drop that cuts a trace. The test prints how often each shape came and fails under a floor, as for the aggregate shapes today.
  - New checks in the model test after every commit and reopen: every text reads back equal; no piece without a recipe that names it.
  - Planted bugs, each must fail the model test: the end mark one position early; left(k) without the end mark; no test of neighbours across two runs; a piece of 3 words in the middle of a text; the count of an upsert not moved; a piece shared over two hours; the `p_trace` delete of `delete_trace` left out; a table miss that takes the pieces of another hour.
  - `magpie-stress crash --durability disk` and `os`, with long texts and text-changing upserts, and with `--big-from 2`.
  - `the_bytes_are_gone_after_a_purge` with the three new secrets of 5.3.
  - `testdata/query-examples.json` through Node, Python and the server, with pieces on.
- Timed, back to back with pieces off, on `small`, `heavy`, `real-swe-smith`, `real-wildchat`: the load, Q1 to Q8 and Q12 to Q21, the live scenario, a count of a word of each row of the table in 3.9, a list of 50 with previews, `get_trace`, `export`. Peak memory. A 10 M span run of `magpie-scale` with `segments` and `delete`.
- **Stop if**, after step 4 was tried:
  - the load on `real-wildchat` (no repeats) is slower by more than 20%; or
  - Q1 or Q3 (a rare word, a phrase) is slower than 3 times today; or
  - Q2 on `heavy` is above 5 ms (today 0.58 ms; the fastest rival with a small store, Quickwit, 9.76 ms); or
  - the peak memory of the load grows by more than 25%.
  Then pieces stay an option that is off, for stores where size matters more than search, and the default path is D69 plus 9.1 for old data.

**Step 4. Make the join cheap.**
- What: step 1 per time window, asked by the segment that the list visits (3.2). A term look-up per trace when few traces match; the switch point is measured. "The rare side first" for border queries (3.4). The short way for `anySpan` with one word (3.7).
- Proves: a list of the newest rows does not read the whole store; a rare word costs what it costs today.
- Tests: the model test (the answers must not move). A planted bug per short cut: a time window one hour too small; the short way taken for two words.
- Timed: as step 3, and the trace list on a 100 M span store.
- **Stop if** a short cut gives less than 20% on the query it is for: leave it out.

**Step 5. On by default.**
- What: `Options::pieces` on. `docs/FINDINGS.md` gets a new F section with the measured sizes and times, PLAN.md the decisions, MARKET.md its cell. The block size stays 16 KB until ANU-71.
- **Stop if** the measured table of step 1, made again on real stores, does not hold.

**Step 6 (only with data). Pieces shared by the traces of one hour.**
- First the measurement: the counting tool on an export of a real store with real times, scope "one hour, all traces".
- **Go only if** it finds 10 points of repeats more than "trace and hour".
- Then: a second kind of piece that has no trace; an indexed list "shared piece to spans" (few different pieces, long lists); a check of users on delete; the hash argument of section 6.

**Step 7 (option). No positions on pieces, a check of the text** (first row of 8.3). Its own decision, after step 5 has times for phrases.

## 11. Open questions

| # | Question | Why it is open | The experiment |
|---|---|---|---|
| 1 | How much do traces of one hour share in real traffic? | The times of three data sets are made up (5.2). The answer is between 34% and 52% on coding traces | Step 6: the counting tool on an export with real times |
| 2 | Does a Tantivy merge keep the order of the values of a number column? | Read for the writer, not for the merge (1.3) | Step 1: write, merge, read back. Else each value holds its place |
| 3 | What does a dictionary look-up per trace cost against a pass over the column, and where is the switch? | Counted, not timed | Step 4: both on `heavy` and on a 10 M store, for 10, 1,000 and 100,000 traces |
| 4 | Is a table miss rare enough to hash the text again? | It depends on how long traces live against `trace_cache_spans` | Step 3: count misses and bytes read in the live scenario and in `magpie-stress soak`. If they show: a 64-bit hash column |
| 5 | Can a schema 8 store be opened in place? | Its segments are valid schema 9 data (all inline). Tantivy has no call to change a schema; `meta.json` would be written by hand | A copy of a store, the schema in `meta.json` replaced, every test of `bench/magpie/run.sh`, then a merge of an old and a new segment |
| 6 | Previews (ANU-71) | With pieces a preview reads two blocks. If ANU-71 keeps a short preview on the summary or the span, pieces do not matter for lists | Decide ANU-71 first, or with step 3 |
| 7 | Recipes on full history | 6.5 M runs, 7% of the estimated store. A message border breaks a run | After step 1: count runs if the pieces that a text makes are numbered after the pieces it found |
| 8 | The 16,384-word limit | The same rule, but the words of a segment change (3.5) | Step 3: the queries of `inside_a_word_limit` on a store with pieces, and on one segment against many |
| 9 | Which block size once pieces are in | 16 KB, 256 KB and 1 MB were counted for the piece text only | Step 3: the settings of F46 again, with the list with previews |
| 10 | SHA-256 or BLAKE3 | Both are a new dependency of the core. Speed on this CPU not measured | Step 1: bytes per second of each on 1 KB inputs |
| 11 | `indexing_threads` above 1 | A piece and its span can go to two segments of one commit. Deletes go by operation number, so it should hold | Step 3: the model test with 4 threads |
| 12 | How many bytes per piece document, really | 20 is an assumption | Step 1 |

## 12. What it does to the decisions of PLAN.md

**Kept as they are:** D1 and "what we do not build" (no index of our own, no blob store); D2; D4; D5; D6, D15, D25 (the write log holds whole spans); D13, D17 (two indexes, traces first, `repair`); D18; D19; D24 (no JSON shape changes); D26; D30; D32; D35; D38; D39; D40; D41; D46; D47; D48 (the same Tantivy queries, on pieces); D51; D52; D53, D54; D55; D56; D61 to D66; D67, D68.

**Changed in a detail, said here:**
- D14: an `upsert` also removes the pieces that only the old version used (4.3).
- D22: the commit size counts new piece bytes and inline text, not the full text (4.4).
- D23, D42: the merge limit is per document (spans and pieces), from new bytes (4.4).
- D33, D44, D45: a read puts the text together from pieces; a preview reads one block more (3.8).
- D36: unchanged for the list. But a count of one word alone is no longer a number from the word list (3.7).
- D37: the tokenizer of spans does not change. Pieces get a second analyzer with the two marks (1.2).
- D69, D70: the block size stays an option. With pieces, small blocks cost far less space (8.2).

**New decisions, if this is built:** a piece is a document type of the span index (1.1); the scope is one trace and one hour (4.2, 5.2); a recipe is a column of runs (1.3); borders are found with a start mark and an end mark (3.4); no hash and no count of users on disk (4.2, 4.3).

## 13. Sources of the numbers

**Result files in the repo (measured):** `results/disk-parts-<data>.json`, `results/disk-parts-<data>-zstd9-b1048576.json`, `results/disk-index-options-<data>.json`, `results/disk-repeats-<data>.json`, `results/TABLES.md`, and F46 in `docs/FINDINGS.md`.

**Counted for this design** (the programs are in `bench/pieces-estimate/` and their outputs in `results/pieces-estimate/`; they were run from `/tmp/anu72/`, so the commands below show those paths; step 1 of the build plan makes these counts again as real bytes):

```sh
D=<checkout with the data>/data
node --max-old-space-size=14000 /tmp/anu72/cut.mjs $D/heavy/spans.ndjson /tmp/anu72/out/heavy.json
# the same for small, real-swe-smith, real-wildchat
node --max-old-space-size=14000 /tmp/anu72/cut.mjs $D/real-swe-smith/spans.ndjson /tmp/anu72/out/real-swe-smith-full-history.json full-history
node /tmp/anu72/est.mjs                      # the estimates of section 8 -> /tmp/anu72/out/estimates.json
node /tmp/anu72/show.mjs /tmp/anu72/out/heavy.json   # a short view of one output
node /tmp/anu72/text.mjs $D/real-swe-smith/spans.ndjson | zstd -9 --long=31 -T3 -c | wc -c   # /tmp/anu72/out/whole-stream.txt
node --max-old-space-size=8000 /tmp/anu72/cut2.mjs $D/real-swe-smith/spans.ndjson /tmp/anu72/out/lines-swe-smith.json   # the line-end rule of 2.4
```

**The rules of the counting program**, enough to write it again:
- A text is `input` or `output` of a span. Under 256 bytes: inline. `full-history`: as `magpie-bench repeats` builds it: the input of each `model_generation` span is every earlier model input and output of its trace, then its own.
- The gear hash is 32 bits wide (a window of 32 bytes): `h = (h << 1) + GEAR[byte]`, a cut wish where the top `log2(target)` bits are zero, from `target / 4` bytes on, forced at `target * 8`.
- A safe border: after an ASCII byte that is not a letter, a digit or a backslash; or between two characters whose first byte is 0xE3 to 0xE9 (Han and kana). A piece that is not the last has 8 words.
- The end bytes: ASCII bytes at the end that are not letters or digits, at most 256.
- The known end piece: looked up by trace, hour and the first 16 bytes; taken when its MD5 is equal, and when the byte after it does not continue a word.
- A piece is equal to another when its MD5 is equal.
- Words: runs of ASCII letters and digits and of other non-ASCII bytes, lower case; a Han or kana character is a word. This is a short copy of the store's rules: on swe-smith it counts 135.77 M positions where the store has 136.07 M.
- The hour of a span is `startedAt / 3,600,000`.
- zstd through Node 24 (`zlib.zstdCompressSync`), each block alone.

**Limits.** One machine. No store with pieces was built. No time was measured. The word rules and the border rule of the counting program are a short copy. The times of three data sets are made up. The rivals' numbers are from old runs on `heavy` only.
