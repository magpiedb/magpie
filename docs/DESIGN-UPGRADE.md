# Design: a store of an older format opens in a newer build, with no export and import (ANU-73). Version 2.1

**Status: part A is BUILT (gate T 2026-12-02, F66; gates D and F 2026-12-03, F76, D250 to D255; see "Built" in each gate). Part B is a design: nothing of it is built.** Below, the text of version 2.1 as it was written (design date 2026-12-02); where the code differs, the "Built" notes say so. Date: 2026-12-02. Base: `00c2c58`. Every statement about the code names its file and function, read on that commit. Every time, size and memory number is **not measured**.

**The document has two parts, with a hard line between them.**

- **Part A, before the first public release:** only what a published build fixes for ever. Three small changes: the tie rule (first, on its own), the door with the rule of the write log, the fixtures. **This is what gets built now.**
- **Part B, at the first format change after launch:** generations, the upgrade itself, S3 of a new generation, downgrade, the measurements. A design for later. **No gate of part B is planned.**

**Version 2.1 (2026-12-02):** the tie rule (A2, gate T) is done again with NO format change: schema 11 stays, no column, no stored value, no payload field. Two small changes to the door (the names in `wal/`; the flush order of the S3 restore is built in gate D). The rest is version 2.

Version 2: `git show 3a51e82:docs/DESIGN-UPGRADE.md`. Version 1: `git show ca2bec5:docs/DESIGN-UPGRADE.md`. Input: `docs/market/11-upgrade-and-takeover.md`, Question 1.

## The review of version 1, and what version 2 does

A second model read version 1 (verdict: "build after these changes"). I read each finding against the code. **I could show none of the five to be wrong.** Two more points of the review correct statements of version 1.

| Finding | Checked in the code | Version 2 |
|---|---|---|
| 1. A delete in the tail of the log must not be run as a new query | True. `Store::delete_traces` (`store/delete.rs`) makes the record from the filter itself (`self.record(&OpRef::Delete(what))`); `Writer::delete_inner` returns with no commit when nothing matched (`if nums.len == 0 && report.scores_deleted == 0`); the replay in `Store::open` runs the filter again (`w.delete_traces(&what, seq)`). And the record holds the text of the filter, not masked | B7: a delete by filter in a tail is never run by a newer build, and its effect is proved to be nothing or not promised. A3 keeps the fact that makes the proof. The privacy limit: section A6 |
| 2. A summary is not a function of the set of spans | True. `Running::add` (`trace.rs`): "of two spans with the same key ... the one that came first counts". Version 1, section 6, said the opposite | A2: the copy order, with no format change. Built first |
| 3. The flush order of publish and of the S3 restore is not complete | True for the text of version 1. True for the restore of today: `restore_locked` and `restore_done_locked` (`crates/s3/src/writer.rs`) flush each file and the store folder, not `traces/`, and the mark is not flushed before the download | B4 (the whole order of publish). The restore: built in gate D |
| 4. A log number in the payload does not say how to read a log file after a stop in the change | True: version 1 left it open | A3: the form of a log file is in its name, for ever. B7: what a change of the form does |
| 5. With S3, a refused build still writes the local note and a claim | True. `prepare` (`crates/s3/src/writer.rs`) calls `write_note` and `put_manifest` before `Store::open`; it never looks at the version of the local store | A3: the local door is the first thing of `prepare`; the door on the manifest comes before the probe, the download and the claim |
| Correction: an older build does not always take the store from a healthy writer | True. `prepare` refuses an empty folder while the newest manifest is younger than its lease, unless `take_over`. Fact 12 of version 1 said too much | Fact 11 below |
| Correction: a segment with no column of a new number field is an ERROR for `u64()`, not an empty column | True. `FastFieldReaders::column` errors when the column is not there, and the writer makes a column for every fast field of the schema (`record_column_type` in `src/fastfield/writer.rs`). Version 1 guessed wrong in its "not checked" list | One line in the backlog; condition C5 of B6 |

The review's answer on the smallest first release is taken as decided: one number, no new layout before launch.

## Summary

1. **Part A, change T (first, no format change): one order over the copies of a span id, made only from values that the documents hold.** On an equal key the summary takes the smaller copy. The long preview takes the copy whose text starts with the preview that the summary keeps. So the short and the long preview take the same copy, whatever the order of the documents.
2. **Part A, change D: the door.** One compatibility number, in a small record in the store folder and in both commit payloads. Every open reads first and changes nothing before it knows the store: `Store::open` (writer and read-only), `open_on`, the S3 writer (`prepare`, the claim, `restore`), the S3 reader.
3. **Part A, in change D: the rule of the write log.** The form of a log file is in its name and never changes. A delete that changed something is in a commit before its call returns.
4. **Part A, change F: three fixture stores of the release format** (clean, with a tail, stopped between the two commits), made by the release build, and the test that every later build must pass on them.
5. **No new layout before launch.** The door of release 1 describes the layout of today and refuses a higher number.
6. **Part B, later:** a newer build makes a new generation next to the old files (`gen-N/`), checks it, and publishes it with one atomic replace of the record. Two kinds of build: a rebuild from the stored documents, and a relink for a compatible change.

## 0. Words used

| Word | Meaning |
|---|---|
| store folder | the folder that `Store::open` gets. One store = one folder = one writer process |
| copy | one of several live span documents with the same trace id and span id. `write` makes copies; `upsert` leaves one |
| pick | a place in the code that takes one span, or one copy, where several could be taken |
| copy order | the one order over the copies of one span id: the fact part, then the kept texts, then the export line (A2) |
| the number | the compatibility number of a store: what a build must know to read it right. `SCHEMA_VERSION` today |
| the record | the file `store.json` in the store folder. Part A: it holds the number |
| the door | the first thing of every open: it reads the number and decides. It changes nothing |
| tail | the records of the write log that the last commit does not hold |
| apart | the two indexes are at different commits: the writer stopped between its two commits |
| generation | part B only: one complete set of the files of a store, in a folder `gen-N` |
| R | the number of the first public release |

## 1. What the code does today

Read on `00c2c58`.

1. **The version.** `SCHEMA_VERSION` is 11 (`span.rs`). It is in the payload of every commit of both indexes (`CommitInfo` and `payload()` in `store.rs`), a string in Tantivy's `meta.json`. `payload_seq` refuses every other value; `check_schema` refuses a schema that is not the schema of the build.
2. **A writer open changes files before it knows the version.** The order in `Store::open`: `WriterLock::acquire`, `refuse_unfinished_download`, `wal::refuse_damaged`, **`wal::empty_spool` (removes files)**, then `open_index` with the check.
3. **A folder with no `meta.json` becomes a new store**, whatever else is in it (`Store::open`, `create_index`).
4. **`CommitInfo`, `Op` (`wal.rs`) and `Undo` (`store.rs`) take unknown JSON fields without a word.** `Span` and `Score` refuse them.
5. **The write log has no version.** A file is `wal/<number of its first record>.log`; a record is `len u32 | crc32 u32 | seq u64 | JSON of Op` (`wal.rs`). `Wal::open` takes only names that end in `.log`; **a file with another name is not read and not reported**. `read_files`: a cut or damaged record ends its file; a whole record that cannot be read stops the open (D25).
6. **A replay** (`Store::open`): spans through `prepare_spans` and `Writer::apply`, with no mask, no price and no depth rule; scores through `Fields::score_to_doc`, which normalizes (`Score::normalized`); a delete by filter runs its filter again.
7. **A delete** (`store/delete.rs`): the record is appended before the filter is run. `Writer::delete_inner` commits everything before it, runs the filter, and then: a delete that matched something commits (`commit_inner` with `Alone::Delete`) before the call returns; a delete that matched nothing returns with no commit, and its record stays in the log until the next commit.
8. **Apart.** `traces/` commits first. `Writer::repair` takes the traces commit back from the `Undo` of the commit record, or finishes it for a drop (`finish_drop`) and a delete (`finish_delete`).
9. **One writer.** `WriterLock` on `.magpie-writer.lock` (D97); `internals::writer_lock` for code that changes a folder with no store open.
10. **An atomic replace of a file exists:** `IndexDir::atomic_write` (`dir.rs`): a temporary file, a flush to the drive, `rename`, a flush of the folder.
11. **In a bucket, a build acts before it knows the version** (`crates/s3/src/writer.rs`, `prepare`): it writes a test object (`Bucket::refuses_a_second_create`), the local note (`write_note`), downloads (`restore_locked`), and makes its claim manifest (`put_manifest`), all before `Store::open`. The lease limits the harm: an empty folder is refused while the newest manifest is younger than its lease, unless `take_over`. A folder that made the newest manifest does not wait.
12. **The manifest** (`crates/s3/src/lib.rs`) holds both `meta.json`, so both payloads. `Bucket::manifest` refuses another manifest format. `Reader::update` (`reader.rs`) shows a new manifest to its folders before the store has accepted it.
13. **The picks among copies.** A2 has the table.

## 2. What follows from "nothing was ever published"

- No reader for the stores of today is needed. The oldest store that must be upgradable is a store of release 1.
- What a published build writes, and how it refuses, is fixed for ever. Part A is the list of those things, and nothing else.
- The format can still change for free. Part A does not use that: no change of part A changes a byte of an index or of a log file.

---

# PART A. Before the first public release

**Scope.** Four things, and only these: (A2) which copy a pick takes; (A3) the door; (A3) the rule of the write log; (A4) the fixtures. Three changes: T, D, F. Each can be reviewed alone. T is first: the pieces work needs it before gate 3b merges.

## A1. The invariants of part A

- **A-I1, a pick is a function of the store.** Which copy a pick takes depends only on values that the documents hold. Not on the order of the documents, of the segments, or of the writer's memory. A merge, a purge, a rewrite of the documents of an hour, an upgrade and a restore do not change it.
- **A-I2, one copy for both previews.** The preview that a summary keeps (200 characters) and the long preview of a list are texts of the same span document.
- **A-I3, the door.** No open changes a byte of a store, of its folder or of its bucket before it has read the number and accepted it. The one exception: the two lock files (`.magpie-writer.lock`, `s3-writer.lock`), which are empty.
- **A-I4, a log file says its form.** A later build can tell how to read every log file that a build left, from the file alone.
- **A-I5, no promised effect waits in a tail.** A delete that changed something is in a commit before its call returns.

## A2. The tie rule: the copy order (change T). No format change

Schema 11 stays. No new column, no new stored value, no payload field. (Version 2 had a write number on every span document: see "Not chosen".)

**Built (gate T, 2026-12-02; F66, D140 to D144).** Where the code is not as this section says, the code is right; the differences:

- **Rule 2 is worked out when the summary is made, not in `Least::add`.** A `Least` keeps "the first that came" and the count `n` as before, and nothing more (no fact part per pick: it would be copied at every take of a pick, and a pick takes often, for example the output pick of spans that come in time order). `Running::summary` gets every span of a span id from the writer's facts (`Facts::copies`; a big trace: its table of places) and asks for them only for a pick with `n > 1`. So a store with no copies does no new compare at all.
- **The copy taken is named by more than (span id, start).** The root pick has the root flag in its key, the output pick the end, the input pick neither; two copies with one start and another root flag or end were each alone on their keys, and the read of the text at a commit (first live document with that span id and start) could take the other one. A `Source` now has the root flag and the end of its copy; the commit's read (`query::Of::One`) asks for them; the text of the last commit is taken again only for the same copy (`Source::is`). For a pick with `n > 1` and copies of an earlier commit equal in the fact part, `Of::Tied` reads every live copy with that start.
- **Rule 1 is "starts with" first (the brief's decision 1).** The long preview reads the first live copy with the text, as before; if it starts with the kept preview, done (the normal case: one compare of at most 200 characters on a text already read, no walk to the last segment). Only if not: every live copy, those that start with the kept preview, the least by the copy order; none is an error. Steps 3 to 4 of rule 1 below (the key of the pick) are not built.
- **Rule 3, lists of rows.** Checked in the gate: `trace_spans` and `search_query` give every copy, in no promised order among one key, and a page that ended between copies could give one copy twice and skip the other (two copies with other content). `TopByTime::finish` now orders the copies of a key by the copy order of their stored values (D143; the review of gate T showed that an order by the place of the document changes with a background merge, with no new commit): one order on every page of one commit, whatever a merge does.
- **`export` and `import` are not changed** (open question 8, the brief's decision 2).

### The honest answer first

Copies come from `write`. Its docs say what it is for: "`write` does not look for an older version of a span: writing the same span twice stores it twice. This is the fast path for spans that are written once, when they are complete. Use `upsert` otherwise" (`store.rs`). So copies with different content are a caller's mistake that the docs warn about. **The rule has to be stable. It does not have to mean anything.**

One case is a wrong answer on a normal path today, on `main`, and the review of the pieces work found it: `upsert` of a span and `write` of the same span id with another start time. The summary takes the copy with the earlier start. The long preview takes the first live document of that span id in index order, which can be the other copy.

### What each pick does today

| Pick | File, function | Today |
|---|---|---|
| The summary: root name, user, session, and which span gives each preview | `trace.rs`, `Running::add`. Keys: `(not root, started_at, span_id)` for the root; `(started_at, span_id)` for user, session and the input; `(latest end, started_at, span_id)` for the output | the least key. Copies with one key: `Least::add` keeps "the one that came first". For a trace in the writer's cache that is the order in which the spans came (`Facts::slots` in `store.rs`: "the spans in the order they came"; `Facts::summary` runs `Running::of` over them, or keeps a running summary for a big trace). For a trace that the cache let go, `Writer::commit_inner` makes the facts again with `committed_facts` (`trace.rs`): segment by segment, then document order |
| The kept preview of a span of an older commit | `Writer::commit_inner` calls `stored_texts` (`query.rs`) with `started_at: Some(..)` | the first live document in index order with that trace id, span id and start |
| **The long preview** (a list with `preview_chars` above 200) | `Store::trace_texts` (`query.rs`) calls `stored_texts` with **`started_at: None`** | **the first live document in index order with that trace id and span id that has the text: any copy, any start** |
| `get_span` | `export.rs` | the latest start; of copies with that start, the highest document address. The docs say "any one" |
| `get_trace` | `query.rs` | sorted by `(started_at, span_id)`; copies with one key stay in document order |
| `export` | `export.rs`, `Export::next_row` | by start; spans with one start by the order in which their segments were opened, then document order. The docs say "no promised order" |

So today an answer can change when documents move: a merge, a purge, the rewrite of an hour (pieces), a rebuild (part B).

### The copy order

One order over the copies of one span id. It has three parts. A later part is asked only when the parts before it are equal.

1. **The fact part.** These fields of `SpanFact` (`trace.rs`), in this order: `is_root`, `kind`, `name`, `model`, `user_id`, `session_id`, `service`, `environment`, `has_error`, `ended_at`, `input_tokens`, `output_tokens`, `cost_nanos`, the five numbers of `more`, `first_token_ms`, `has_input`, `has_output`. False before true; a value that is not set before a value; numbers by value; text by its bytes.
2. **The kept texts.** The first 200 characters of the input, then of the output (`trace::kept`).
3. **The line.** The JSON line of the span as `export` writes it (`Export::line`: every stored value, the costs as whole nano-dollars), by its bytes. Two copies with the same line are the same answer: any of them.

**Why these fields: both paths have them, with the same values.**

- A span that arrives: `SpanFact::of(&Span)` (`trace.rs`), called in `prepare_spans` (`store.rs`), after `normalize`, the cost and the mask.
- A span that is read again from the index: `FactColumns::fact(doc)` (`trace.rs`), one column for each field.
- Each column is written by `Fields::to_doc` (`span.rs`) from the same span, and the two functions agree on what "not set" is: `name` is absent when it is empty (`of`: `(!s.name.is_empty()).then(..)`; `to_doc` adds no empty name); a cost that is not set is 0 in both (`unwrap_or(0)`); the five of `more` are 0 when not set in both; `ended_at` and `first_token_ms` are not set in both.
- **`tags` are left out of part 1.** `of` keeps the caller's order; `fact` gives the order of the column (`term_ords`). I did not check that the two agree. They are in part 3.
- **In the stored document:** name, kind, model, user, session, service and environment are stored (`exact` in `span.rs`); the times, the token counts and the costs are stored numbers; `is_root`, `has_error`, `has_input` and `has_output` are not stored, but they are made from stored values (the parent id, the status and the error, the two texts). So a reader makes part 1 of a stored span with the same function: `SpanFact::of` on the span of `Fields::from_doc`, with the three costs taken as the stored whole numbers, as `Export::line` does (through a float they can be one nano-dollar off above 2 million dollars).

**What the fact lacks: the two kept texts (part 2).** A fact has them only for a span written since the last commit (`texts` in `SpanFact`; `Facts::forget_texts` takes them away at the commit; `FactColumns::fact` gives `texts: None`). To keep them on every fact: two previews of up to 200 characters, 400 bytes for ASCII text and up to 1,600 bytes for other scripts, on a fact of about 450 bytes (`cache_memory`). **Not taken.** Part 2 is read from the stored spans, and only for copies that are equal in their key and in all of part 1.

### Rule 2. The summary's pick on an equal key

`Least::add` (`trace.rs`), in its branch for an equal key: **the copy with the smaller fact part wins.** For that, a `Least` keeps the fact part of its winner: a few values for each pick of a big trace in the cache, nothing for each span. The branch for an equal key is reached only when two spans of one trace have the same span id and the same start: a store with no copies never gets there.

Equal in the fact part too (a full tie): the copies can still differ in their texts, and the root, the input and the output pick carry a text. Then **the smaller kept texts win** (part 2). Where the texts come from:

- a copy written since the last commit: its fact has them;
- the winner of the last commit, in a trace in the cache: `Last::texts` and the root of a running summary have its kept texts (`store.rs`, `trace.rs`);
- any other copy: a read of the stored spans, in `Writer::commit_inner`, where it reads the kept preview of an older span today. Today `stored_texts` takes the first live document with that trace id, span id and start. New, **only when the pick counted more than one span on its key** (`n` in `Least::Is`): it reads every live document with that key, keeps those with the fact part of the winner, and takes the smallest kept texts.

Copies equal in parts 1 and 2 give the summary the same values in every field it has. So the summary is a function of the live documents: at arrival, after a re-read from the index, after a merge, after the rewrite of an hour, after an upgrade.

In the common mistake, a span written with `write` at its start and again at its end, the two copies differ in `ended_at`: part 1 decides, with no read. The copy with no end wins, which is the copy that came first: the answer of today for a trace in the cache.

### Rule 1. The long preview takes the copy that the summary took

**Built as "starts with" first (D142):** the first live copy when its text starts with the kept preview; else every copy, the least by the copy order of those that start with it; none is an error. Copies equal in their first 200 characters that differ after can give either (backlog). The steps below are the design that was not built.

**What the summary keeps, exactly** (checked in the code): `tr_input` and `tr_output` hold the first 200 characters of the text of the source span. Characters are Unicode scalar values (`trace::preview`: `char_indices().nth(n)`), so the cut is at a character boundary. The text is the masked text: the fact is made after `Mask::span` in `Store::add`, and a record of the log holds masked text. The text is the whole text, with its end bytes: a text that is cut into pieces is read as its values in order and then its end bytes (`Fields::text_start`, `stored_text` in `span.rs`). A kept text of fewer than 200 characters is the whole text, and `Store::trace_texts` then reads no span (`kept.chars().nth(KEPT_PREVIEW_CHARS - 1).is_none()`). **So a long read happens only with a kept preview of exactly 200 characters, and "starts with" is a compare of bytes.**

The read (`stored_texts`, for `Store::trace_texts`):

1. It finds the live documents with the trace id and the span id that have the text, in every segment. (Today it stops at the first.)
2. **One document: it is the copy.** The read is the read of today.
3. More than one: it reads the start of each, and keeps the copies whose text starts with the kept preview.
4. One left: it is the copy. Several left (they are equal in their first 200 characters): the smallest by **the key with which the summary picked that preview, then the copy order**. The key comes first for a reason: the output preview is of the copy that ended last, so an order that starts with the start time would take another copy. The reader knows the key as `Running::summary` does: a source that is not named is the root (the root key over the live copies of the root span id; if that copy has no such text, the key of the input or of the output pick); a named source has the key of the input or of the output pick.
5. **None left: an error** that names the trace and the span id. It is not an answer with the kept preview alone, and not the first copy.

**Why this is the summary's copy.** The summary's source S is the least, by key and copy order, of all live spans of the trace that have the text. S is a live copy of the named span id, and its text starts with the kept preview, which is cut from it. So S passes step 3, and no copy that passes is smaller than S by the key and parts 1 and 2. What step 4 takes is S, or a copy equal to S in its key and in parts 1 and 2: the same for every field of the summary. Part 3 then makes the choice one copy.

**What "none left" would mean.** The summary and the spans are read at one commit (`Follow`, and the writer's snapshot), and the summary is the summary of the live spans. So no match means one of: the two indexes are not at one commit; a document was written again with another text (a fault in a rewrite); a damaged file. Each is a fault that must be seen, as a stored text of events that cannot be read is an error (D109).

**The cost in the normal case, said plainly.** To know that there is one live copy, the read must look in every segment. Today it stops at the first match. That is one look in the word list of trace ids for each later segment, for each long preview: no read of a stored span, no compare of text. A list with `preview_chars` of 200 or less, and every session row, does not come here at all. **Not measured.** The gate measures it, and its stop rule is about exactly this.

### Rule 3. Every other place

**Built:** `get_span` and `get_trace` as below. `trace_spans` and `search_query`: checked; every copy is a row, the copies of a key by the copy order (D143). `export`: no change.

| Place | What changes |
|---|---|
| `get_span` (`export.rs`) | of the copies with the latest start: the smallest by the copy order. It already finds every match; it reads more than one stored span only when copies have one start. Its docs: "of copies that start together, the smallest by the copy order" |
| `get_trace` (`query.rs`) | sorted by `(started_at, span_id)`, then the copy order. The compare goes on only for two spans with one key; it has both spans in its hand |
| `Store::trace_spans` (`export.rs`, the light list) | every copy is a row. How it orders two rows with one key was not read: checked in the gate |
| **`export`** | **no change, and here is why.** The export picks no copy: it gives every one. Only the order of lines with one start is open, and its docs say so. To make that order a function of the documents, every run of spans with one start would have to be put in order, also in a store with no copies: many spans share a millisecond. That is work for each span in the normal case, which the stop rule of this gate forbids. Nothing in the store depends on the order: with rule 2, a rebuild that feeds spans in the order of an export gives the same summaries. The one reader that the order touches is `import`, which keeps the later line of two copies with one start (`import.rs`): an export and an import of a store with such copies keeps one of them, which one is not promised. One line in the docs of both |

### What the pieces work gets from it

Nothing to carry. A document that is written again holds the same values, so it has the same place in the copy order. The follow-up test is in the gate.

### Not chosen

- **A write number on every span document** (version 2). The writer gave each span document a number in the order of the write log, in a new column; a pick took the lower number ("the copy written first"); the summary kept the number of the source of each preview; one counter was in the commit payload. It is the simplest rule to state and to check. Not taken: it is a format change and a column on every span of every store, for a mistake that few callers make; disk is the first thing this product must win on; and its disk cost was not measured.
- **The start time of the source in the summary.** It binds the long preview for two copies with two starts. It is a new stored value too, and copies with one start still need a rule.
- **Refuse copies with different content.** `write` would have to look for the older version: it would be `upsert`.
- **"Starts with" alone, with no walk to the last segment:** take the first live match when its text starts with the kept preview. No cost at all in the normal case. But two copies that are equal in their first 200 characters and differ after would again depend on the order of the documents. It is the way back if the walk costs time (the stop rule).

## A3. The door, and the rule of the write log (change D)

### One number

- **The number is `SCHEMA_VERSION`** (11 today; change T does not move it). From release 1 on it changes with anything that an older build would read wrong: a field, the tokenizer, a rule of summaries or sums, the form of a log record, the layout of the folder, Tantivy's `INDEX_FORMAT_VERSION` (a test pins it to 7 next to the number).
- **Release 1 opens a store when the number is R, and refuses every other value.** That is the check of today (`payload_seq`), moved to the front and asked everywhere.
- **Why one number is enough.** Builds are a line: a build with a higher number knows everything that a lower number means. A list of features is needed only when two optional things can be in a store one without the other AND a build can know one without the other. No such pair exists for release 1. Pointers of pieces are not that case: if pointers are published after release 1, the number goes up first. What a higher number costs a store (nothing, a relink, a rebuild) is decided by the newer build, not by release 1. I found no case where one number is not enough for release 1.

### The record

`store.json` in the store folder: `{"format":"magpie-store","compat":11}`. Unknown fields are refused. Written with the steps of `IndexDir::atomic_write`.

- **Why a file, when the payloads have the number:** a later layout can have no `meta.json` in the store folder (part B). Release 1 must still find a number there, and refuse. Without the record it would make a new, empty store in that folder (fact 3).
- **Order:** a new store writes the record first, then the indexes. A later build raises the record before it writes the first thing that needs the higher number. So the record is never below a payload.
- The record of a store of release 1 never changes.

### What the door reads, and when

`door::look` reads and writes nothing: the record; the mark `s3-restoring`; the payload of `meta.json` and of `traces/meta.json`, with the small reader of `commit_seq`, not with Tantivy. All three numbers must be R. A `meta.json` with no payload and no segment is "no commit yet", as today.

| The folder has | A writer open | A read-only open |
|---|---|---|
| nothing but lock files and the S3 note | a new store: the record first | "no store" |
| no record, and other files | refuse: not a store of a published build | the same |
| a record or a payload with another number, or a record with an unknown field | refuse, and say the number and the build's number | the same |
| the record and both payloads with R | go on | go on |

Only after "go on" a writer does what changes files: `refuse_damaged`, `empty_spool`, the indexes, `Wal::open`.

| Way in | Where the door goes |
|---|---|
| `Store::open`, writer | right after `WriterLock::acquire` |
| `Store::open`, read-only | first; no lock, no file made |
| `Store::open_on` (two folders, no path) | both payloads; the record when the span folder has one (a folder that does not know the name says "not there", as for the mark of a download today) |
| `magpie_s3::prepare` | **the local door first**, under the writer lock of the folder, before the probe, the note, a download and a claim. Then, **in every round of the claim**: the door on the two `meta.json` of the manifest of that round, before the download and before the claim. The probe (`refuses_a_second_create`) comes after the first manifest passed |
| `magpie_s3::restore` (the direct call) | the door on the manifest it is given, before the first byte. It writes the record after both `meta.json` and before the mark `s3-restoring` goes |
| `Reader::open`, `Reader::update` | the door on a manifest before `show`: a refused manifest is never shown, the reader keeps the one it has, and its status says why |

### The rule of the write log

- **L1. The form of a log file is in its name, and a file never changes its form.** `<20 digits>.log` is form 1, the form of today, for ever. A later form gets another ending. So a build that finds files of two forms after a stop reads each one right, with no number from anywhere else (A-I4).
- **L2. `Wal::open` refuses a name in `wal/` that looks like a log file of another form.** A log file of today is named by `file_for` (`wal.rs`): the number of its first record as exactly 20 digits, then `.log` (`format!("{first_seq:020}.log")`). The rule: a name that starts with exactly 20 digits and a dot, and is not exactly 20 digits and `.log`, stops the open, with the name in the error. Every other name is passed over as today: `DAMAGED`, and a stray `.DS_Store`, do not stop a store. **So a later form must keep the 20 digits and change the ending.** Today a file with another ending is passed over without a word (fact 5): accepted writes in it would be lost. The door comes before, so this is a second guard, a few lines.
- **L3. A delete that changed something is in a commit before its call returns.** True today (fact 7). Change D adds the test that keeps it true, and a line in `crates/core/docs/agent-storage.md`. Part B needs it: it is why a delete by filter that waits in a tail has no promised effect (B7).

**The smallest thing to fix now is L1 and L2:** a written rule, a refusal, and tests. No byte of a log file changes.
**What can wait:** a header in the file, a second form, how a change of the form is made (B7).

**Not chosen: a log number in the payload** (version 1). After a stop between the two commits, the two payloads say two numbers, and nothing says which files are in which form (finding 4).
**Not chosen: a header in each file now.** It changes the bytes of every log file and the place of every reference (`wal::Ref`) for a need that the name already serves.

## A4. The fixtures (change F)

- **Three stores of the release format**, in `testdata/stores/v<R>-<case>/`: `clean` (closed clean); `tail` (stopped with records in the log); `apart` (stopped between the two commits, with `testing::ABORT_BETWEEN_COMMITS`).
- **What is in each:** every field of `Span` and `Score`; text of the languages of `tests/languages.rs`; a span of 64 levels; a cost above 2 million dollars; **copies of one span id with different text, with one start and with two starts**; an `upsert`; scores on a trace, a span and a session; a deleted trace that is not purged. In `tail`: spans, scores, a delete by user id, and **a delete by filter that matched nothing**.
- **Next to each:** `expected.jsonl` (every live span and score after the tail is applied, as the export writes them), `expected-traces.jsonl` (each trace as `find_traces` gives it with `preview_chars` 200 and 201), and `seed.json`.
- **How made:** `make_the_fixtures`, an ignored test of `crates/core/tests/fixtures.rs` (the command is at its top), run with the RELEASE build at the release tag, from fixed made-up writes (`seed.json` names the case; the first plan, the generator of the model test, was not built: gate F). No real data: the test `fixtures_are_what_their_seed_makes` makes the expected files again and compares the bytes.
- **Never changed:** `testdata/stores/SHA256SUMS` and the test `fixtures_are_not_changed`.
- **Size:** a few hundred spans each. **Not measured**; the maker fails above 300 KB for one fixture.
- **The test that every later build must pass: `a_later_build_keeps_the_release_fixtures`.** For each fixture, on a copy: the build ends with an open store, by a plain open or by whatever upgrade it has, with no step of a person. Its spans and scores are `expected.jsonl` as a multiset. Its traces are `expected-traces.jsonl`. In release 1 that is a plain open. **An expected answer is changed only by a decision in `docs/PLAN.md`, never to make the test pass.**
- The full fixture set of version 1 (drops, deletes that are apart, no log, pieces) can wait: B12.

## A5. The gates of part A

After each gate every test is green. Timed runs: a quiet machine, AC power, back to back (Rule 2). Planted bugs go to `results/planted-bugs-anu73.jsonl`.

### Gate T. The copy order. First, on its own. Schema 11 stays

**Built (2026-12-02, branch `t3/gate-t-copy-order`, F66).** With the brief's three decisions: the long preview does not walk every segment in the normal case ("starts with" first); `export` is not changed; a short list of tests (`tests/copies.rs`: `the_two_previews_take_the_same_copy`, `copies_with_one_start_and_two_texts` with a case (c) of wide characters, `a_summary_read_again_from_the_index_is_the_same`, `copies_with_another_root_flag_or_end` (for the copy named by root flag and end), `a_merge_between_two_reads_changes_no_answer`, `get_span_and_get_trace_order_copies`, `a_store_with_no_copies_reads_what_it_read`; `export.rs` `no_copy_starts_with_the_kept_preview_is_an_error`; the model's kind "copies with other content", `Gen::other_copy`, floor 12 for each of its three forms and for the two places where the store meets copies). `the_reproducer_of_the_pieces_review` is not here: it needs `testing::DIRTY` (another branch). Planted bugs: `results/planted-bugs-gate-t.jsonl` (`results/gate-t/plant.py`). Not timed here (the main session times it).

- **Built:** one function for the copy order (`trace.rs`), used by the writer and by every reader; the branch for an equal key in `Least::add`, with the fact part of the winner kept in the `Least`; the read of the tied copies in `Writer::commit_inner`; `stored_texts` for the long preview (every segment, "starts with", the key and the copy order, the error); `get_span`; `get_trace`; the references of the summary rule (`summarize` in `tests/model.rs`, `stress/src/main.rs`), which have whole spans and take the least by key and copy order; the words of `Running`, `get_span`, `export` and `import` in the docs and the package READMEs.
- **Tests:**
  - `the_reproducer_of_the_pieces_review`: its exact steps. In trace t: `upsert` child o at 20 with parent s and input A, then root s at 10 with input A; `write` another root s at H+10 with input B and ten children; commit; then the documents of hour 0 are written again. `find_traces` with `preview_chars` 200 and 201 gives the start of A both times, before and after, after a reopen and after `purge_deleted`, and with the cut on. **A follow-up test:** it needs the forced rewrite of an hour through `testing::DIRTY`, which is not on `main` at `00c2c58`. It is added with the change that brings that switch, and gate 3b of pieces does not merge without it.
  - `the_two_previews_take_the_same_copy`: the shorter form, which needs no pieces. `write` root s at H+10 with input B and ten children with no input, commit; `write` root s at 10 with input A, commit. Then **the same with the two writes in the other order.** In both, `preview_chars` 200 and 201 give the start of A. Expected to fail on `main` in one of the two orders (the long preview gives B). Not run.
  - `copies_with_one_start_and_two_texts`: root A and root B with one span id and one start, equal in the fact part, with texts that differ (a) in the first 200 characters, (b) only after character 200. Written A then B, and B then A. The kept preview and the long preview are the same in all four, and the long preview starts with the kept one.
  - `a_summary_read_again_from_the_index_is_the_same`: finding 2 of the review. Root A (start 100, session A), commit; a span at time 0 and root B with the same span id and start (session B), commit. The summary, the session row and both previews are noted. Then with a cache that holds nothing (`trace_cache_spans: 0`): reopen, `upsert` another span of the trace, commit: the same summary. Fails on `main` (it says A from the cache and B from the index, or the other way).
  - `a_merge_between_two_reads_changes_no_answer`: copies in two segments; the answers of `find_traces` (200 and 201), `get_span` and `get_trace` are noted; the segments are merged (`purge_deleted` after a delete of another trace, and a merge that the test waits for); the same answers.
  - `get_span_and_get_trace_order_copies`: copies in every order of writing give one answer.
  - `no_copy_starts_with_the_kept_preview_is_an_error`: a summary document made by hand in a test store, with a preview that no copy has; the list fails and names the trace.
  - `a_store_with_no_copies_reads_what_it_read`: with the counters that exist (`testing::preview_read`, `testing::work`): a load and a page of long previews on a store with no copies read the same count of stored spans as on `main`, and the branch for an equal key is never taken (a new counter, 0).
  - The model test: a new kind in the generator, **copies with different content**: with one start and a different fact part; with one start, the same fact part and different texts; with two starts. At least 12 times in a run (the rule of `model_big_traces`). `model_json` and the crash test compare every summary with the reference. The model runs with a small cache too, so that traces are read again from the index.
- **Planted bugs:** the branch for an equal key keeps the first (the code of today); the fact part has `tags` in it; the fact part is compared for a span that arrives and not for one read from the index; a full tie takes the first text; the read of tied copies at a commit takes the first live document (the code of today); the long preview takes the first live match (the code of today); "starts with" on the first 200 BYTES; among several, the order starts with the start time for the output preview; no match gives the kept preview with no error; `get_span` takes the highest address; `get_trace` keeps the document order; a cost is compared through a float.
- **Measured:** timed against `main`, back to back, on `small` (no copies): `bench/magpie/run.sh small zstd9-b1048576` and `... live`; a page of 50 traces with `preview_chars` 201 (no check of the benchmark asks for a long preview: a small timed call, in the result file). Counted: stored spans read, and looks in the word list, for that page.
- **Stop rule (Anurag, 2026-12-02): any cost that can be measured on a store with NO copies stops it.** The normal case must do no extra read and no extra compare for a span. The one place where this design does more work in the normal case is the walk of the long preview to the last segment. If the timed page shows it: stop and say so with the numbers. The way on is then "starts with" alone ("Not chosen"), with its limit, decided by Anurag.

### Gate D. The door, and the rule of the write log

**Built (2026-12-03, branch `t3/1ed4a46e`, F76, D250 to D254).** Where the code is not as this section says, the code is right; the differences:

- **The number is 12** (schema 12, F72), not 11: the record is `{"format":"magpie-store","compat":12}`. No schema bump: the record is a new file, and no byte of an index or of a log file changed. A store made before the record is refused as "files and no store.json" (no release has one, D211).
- **The door also reads the names in `wal/` (L2)**, so a read-only open refuses a log file of another form too, and the writer refuses it before the spool is emptied (`Wal::open` asks again).
- **"Empty"** is a folder whose names all start with a dot (the lock file of a writer, a `.DS_Store`, the temporary file of the record) or are `s3-writer.lock` and `s3-writer.json`.
- **A folder with the mark of a download:** the S3 writer and `restore` take it (`internals::door(dir, true)`), and the door does not read its `meta.json`: they are part of the download, which writes both again from a manifest that passed the door (an old S3 test, `a_folder_and_its_bucket`, leaves half a `meta.json` there). A record in it is still asked.
- **`restore` asks the door on its manifest before the writer lock**, so a refused restore does not even make the folder.
- **The probe** (`refuses_a_second_create`) is after the first manifest passed (or after the local door, on an empty prefix), as written; no test sees it: the object is deleted at once.
- **The step hook of the restore** is `magpie_s3::testing::STEPS`; `BEFORE_CLAIM` makes the second round of `prepare` in a test. Planted bugs: `results/planted-bugs-gate-d.jsonl` (`results/gate-d/plant.py`).
- **Not measured:** the time of one open with the door, and of 1,000 small stores opened in a row (a quiet machine: the main session).

- **Built (the plan):** `store.json`; `door::look`; the order of `Store::open`; "a new store only in an empty folder"; the door in `open_on`, `prepare` (local first, then each round), `restore`, `Reader::open`, `Reader::update`; the record in a restore; **the flush order of the S3 restore** (`restore_locked`, `restore_done_locked`: the mark `s3-restoring` is made and flushed, with its folder, before the first download; `traces/` and the span index folder are flushed before the record is published; the removal of the mark is flushed after); L2 in `Wal::open`; the pin of Tantivy's format number; the tests that write a version into `meta.json` by hand (`tests/scores.rs`, `tests/pieces.rs`) moved to the door.
- **Tests:**
  - `a_refused_open_changes_nothing`: stores with another number in the record, in the span payload, in the traces payload; an unknown field in the record. A writer open, a read-only open, `open_on`. Every file of the folder is hashed before and after: the spool and the log too. (Fails on `main`: the spool is emptied first.)
  - `a_folder_that_is_not_a_store_is_refused` (files and no record: no index is made); `a_new_store_writes_its_record_first` (a stop after the record: the next open makes the store).
  - `prepare_changes_nothing_for_a_store_it_refuses` (`crates/server/tests/s3.rs`, MinIO): (a) a local store with a higher number and a bucket with R: no note, no probe object, no manifest (finding 5); (b) an empty folder and a manifest with a higher number: no download, no manifest; (c) the manifest of the second round has a higher number: the same. `restore_refuses_before_the_first_byte`. `a_reader_keeps_its_manifest_and_says_why`.
  - `a_log_file_of_another_form_stops_the_open`: `wal/00000000000000000007.log2` stops it, and the error names the file; `wal/.DS_Store`, `wal/notes.txt` and `wal/DAMAGED.old` do not.
  - `a_delete_that_changed_something_is_committed_when_it_returns`: after the call, a copy of the folder holds the delete in both indexes, and the tail has no record of it. `a_delete_that_matched_nothing_leaves_nothing_to_do`: its record in a tail changes no document at the next open.
  - `a_restore_keeps_its_mark_until_the_store_is_whole` (`crates/server/tests/s3.rs`, with the mark that exists): a test hook notes each step of a restore; the noted order is: the mark and its flush, the files, both `meta.json`, the flush of `traces/` and of the store folder, the record, the removal of the mark and its flush. And a download that fails in the middle leaves the mark and no record: every open refuses the folder, and a second run finishes it. No power cut is made.
  - `the_numbers_of_tantivy_and_of_the_store_change_together`.
  - Every test of today, the model test, `magpie-stress crash`.
- **Planted bugs:** the spool is emptied before the door; only the span payload is asked; the record is not asked; an unknown field of the record is let through; a store is made in a folder with files; a read-only open makes a file; `prepare` writes the note before the local door; `prepare` asks the door only in its first round; the probe before the door; `Reader::update` shows a manifest before the door; a name of 20 digits with another ending is passed over; a `.DS_Store` in `wal/` stops the open; the mark of a restore is removed before the record is there; `traces/` is not flushed in a restore; the record is written after the indexes.
- **Measured:** the time of one open with the door; of 1,000 small stores opened in a row.
- **Stop rule:** one file of a refused store, or one object of its bucket, that changed. A test of `tests/second_writer.rs` that needs a weaker claim.

### Gate F. The fixtures

**Built (2026-12-03, F76, D255).** Today the fixtures are `testdata/stores/v14-clean`, `v14-damaged` and `v14-newer`: store format 14 (disk stage 2, D-s2-7, F87) made them again with the same expected answers, as schema 13 did before it (D282); the `v12-*` names below are those of the first build. The differences:

- **Three fixtures, as the brief of the gate lists them:** `testdata/stores/v12-clean`; `v12-damaged`, which is `tail` and `apart` of A4 in one (the same writes as `clean`, stopped between the two commits of the last commit, with records in the log that no commit of the span index holds, and a cut record at the end of its last log file); and `v12-newer` (`clean` with 4294967295 in its record and in both payloads, a number no build reaches, and a file in its spool). Every open path refuses `newer` and changes no byte: the core (`tests/fixtures.rs`), `magpie-server --dir`, `import` and a tenant of `--tenants-dir` (`crates/server/tests/compat.rs`), and the S3 writer on the folder (`tests/s3.rs`).
- **The content of A4,** with one difference: the delete by user id matched, so it is committed when its call returns (L3) and the tail after it holds spans, scores and the delete by filter that matched nothing.
- **The maker is an ignored test of `crates/core/tests/fixtures.rs`** (`make_the_fixtures`), not `examples/make_fixture.rs`: the maker and the test share one copy of the writes. The data is fixed, not drawn from the generator of the model test: `seed.json` names the case.
- **The expected answers of `clean` and `damaged` are the same bytes** (the crash loses no accepted write), and the test checks it.
- **Measured:** the bytes of each fixture (F76).

- **Built:** the maker `make_the_fixtures`; the three tests; the release step (`docs/agents/commands.md`): make the fixtures at the tag, commit them, never change them after. Before release 1 the tests run on the checked-in fixtures of the current format; these are made again only when `SCHEMA_VERSION` changes, by a decision in `docs/PLAN.md` (D255).
- **Tests:** `fixtures_are_what_their_seed_makes`, `fixtures_are_not_changed`, `a_later_build_keeps_the_release_fixtures`.
- **Planted bugs:** the maker leaves out the copies with different content; `expected-traces.jsonl` is made with `preview_chars` 200 only; the test compares counts.
- **Measured:** the bytes of each fixture.
- **Stop rule:** a fixture whose expected files differ between two runs of the maker.

## A6. A limit of the store of today, found on the way

Not designed here. On the backlog list (Anurag, 2026-12-02).

**The text of a delete by filter is in the write log, and it is not masked.** `Store::delete_traces` (`store/delete.rs`, the line `let record = self.record(&OpRef::Delete(what))?`) writes the filter as it was given. `Mask::span` and `Mask::score` (`mask.rs`) mask spans and scores; nothing masks a delete, and a masked condition would be another condition. So a delete with a text condition, for example a secret that the caller looks for, puts that text into `wal/` in the clear. It stays until the commit that ends that log file: at once when the delete matched, and until the next commit when it matched nothing (fact 7). A store with `Durability::None` writes no such record (`Store::record`). The same holds for the ids of a delete by user, session or trace: they are not masked anywhere.

(A second limit of version 2, the flush order of the S3 restore, is not a limit any more: gate D builds it.)

---

# PART B. At the first format change after launch

**A design for later. Nothing of it is built now. No gate is planned.** It is here for two reasons: to show that part A is enough for it, and so that the first format change does not start from an empty page. It is version 1 with the findings of the review worked in.

## B1. The invariants

- **U1.** The door: A-I3, for every build.
- **U2, one live generation.** At every moment, also after a crash or a power cut at any point, the record names one generation, and that generation is whole and on the drive.
- **U3, the source is not touched** until publish.
- **U4, nothing is lost.** The live spans of the new generation are those of the source as a multiset; the scores are the same set. Every record of the tail that an open of the source would apply is applied, **but for a delete by filter** (B7).
- **U5, no new text.** An upgrade writes no text that the source does not hold, and only into the new generation. It never runs a mask, a price table or the depth rule.
- **U6, numbers only go up:** the commit number (`wal_seq`), the record numbers.
- **U7, no mixed store.**

## B2. The number, later

Still one number. The newer build has a table: for each step of the number, what a store needs: nothing (only the number rises, at the next commit), a relink, or a rebuild. Over several steps the heaviest counts. The oldest number that a build takes is one constant; below it the build names the build to use in between. A second kind of number (features) is added on the day two optional things exist that a build can know one without the other.

## B3. Generations, next to the layout of release 1

- A store of release 1 is "generation 1": its files are in the store folder itself.
- An upgrade builds `gen-0000000002/` in the store folder: the span index, `traces/`, `wal/`, `spool/`.
- Publish replaces the record: `{"format":"magpie-store","compat":13,"generation":2}`. Release 1 refuses it by the number (and by the unknown field).
- From then on the store folder holds the lock files, the record, the S3 note and generation folders. The layout of release 1 lives on only in the source reader of the upgrade.
- **One rule for leftovers:** a writer of a build that knows generations, after the door, removes every `gen-*` folder that the record does not name. A folder that cannot be removed is an error that names it (D106). Release 1 does not know this rule: after an upgrade that did not publish, it opens the store as it was and leaves the folder. The docs of a downgrade say: remove it.

**Not chosen** (as in version 1): a switch of the two `meta.json` in place (two renames; `remove_unfinished` of an older build deletes the new files); a rename of the store folder (often a mount point).

## B4. The upgrade: every state

One process, with the writer lock of the store folder from the first step to the last.

| State | On disk | A crash here |
|---|---|---|
| 1. Inspect | nothing new | nothing happened |
| 2. Prepare | `gen-N+1/`, empty | a folder that the record does not name; the store is the source |
| 3. Build | `gen-N+1/` fills | the same |
| 4. Verify | nothing is written | the same |
| 5. Recover | the tail is in `gen-N+1/wal/`; a normal open of `gen-N+1` applies it and commits | the same |
| 6. Publish | the record is replaced | before the rename: as above. After it: the store is `gen-N+1` |
| 7. Finalize | the files of the source go | a part is left: removed at the next writer open |

No build is taken up again after a crash: it starts again from the source (U3).

**Inspect.** The door. The mark `wal/DAMAGED` refuses (D99). The whole tail is read now with `wal::read_files` and the decoder of each file's form (L1): a whole record that cannot be read stops the upgrade here (D25). Free disk. Tantivy's checksum of the source files (`Index::validate_checksum`; it covers the files that are both managed and named by `meta.json`, not every file).

**Verify** (a rebuild): while it read the source, the build made a sum of a hash of each span, and of each score, and a count. It reads every live stored document of the new generation and makes the same sum: equal, or the upgrade fails. The count of summaries is the count of distinct trace ids. When the table says that the rules of summaries did not change: every summary is equal to the summary of the source. Tantivy's checksum of the new files.

**Recover.** The carried tail must pass the recovery of the NEW build before the source goes: `Span::rules` and `Score::normalized` of the new build can refuse what the old one took. So the upgrade opens `gen-N+1` as a store, before publish: the normal replay, the normal commit. An error here fails the upgrade, and the store is the source. Replay stays in one place.

**Publish, the whole order** (finding 3). "Flush" is the flush to the drive of `IndexDir::atomic_write` (on macOS `F_FULLFSYNC`), not a plain `fsync`.

1. Flush every file that the upgrade wrote or copied: the copies of a relink where a link failed, both `meta.json`, `.managed.json`, the file of the tail. (The files of an index commit are flushed by the commit.)
2. Flush the folders from the inside out: `gen-N+1/traces/`, `gen-N+1/wal/`, `gen-N+1/`.
3. Flush the store folder: the name `gen-N+1` is on the drive.
4. Write the temporary record and flush it.
5. Rename it over `store.json`.
6. Flush the store folder.
7. Only when 6 succeeded: finalize. An error in 5 or 6: report it, remove nothing. Both generations are whole, and the next open takes the one that the record on the drive names.

A kill does not test this order; a test that counts the flushes does (as `testing::MARK_FLUSHES`). A real power cut on APFS or Linux: **not tested by anyone**.

**A read-only store in another process** stays on the generation it opened. After finalize it answers from open files (Unix), and its `refresh` fails with "the store moved: open it again".

## B5. Where the source data comes from

Checked by the review as sound, with finding 2 now closed by the copy order (A2):

- **Every field of a span** is in its stored document (`span.rs`: `schema`, `Fields::to_doc`, `Fields::from_doc`: 29 fields); a cut text is its values in order and its end bytes (`stored_text`). The three costs are read as the export reads them (`span::dollars`), to the nano-dollar.
- **The copy order needs nothing carried:** it is made from values that every document holds.
- **Every field of a score** is in its stored document (`score.rs`: 12 fields); its key is made again.
- **Dead documents are not carried.** A relink keeps them as they are until a purge or a merge.
- **Made again:** summaries, saved sums, session rows, trace numbers, piece numbers. `text_bytes` and `spans` of the payload start new: they size merges, they are not data.
- **A source that is apart:** the three rules of `Writer::repair`, applied while reading: a drop keeps the spans from the cutoff on; a delete keeps the spans whose trace number has a live summary; else the scores of `score_keys` go and `old_scores` come back. The new generation gets the commit number that `repair` would leave.
- **Not in a store:** the text before masking; replaced versions; the spool; the mask counts.

## B6. Rebuild and relink

**Rebuild.** Open the source read-only through `Pinned` (`dir.rs`), with no tokenizer. Walk it with the walk of `Export`, as values. Give spans and scores to a store on `gen-N+1` (`Durability::None`, no mask, no prices, no retention) through one internal call, `Store::replay`: `Store::add` without the depth rule, `normalize`, `settle_cost` and the mask, with `replace: false`, and with the commit number of the source as the record number. Close it. With the copy order (A2), the order of the walk does not decide a summary.

**Relink**, only when all of C1 to C5 hold and a test on the fixture of the version before says so:

- C1. Every document means what it meant. C2. A query gives over an old document the answer it would give if the new build had written it (a new field for new input: yes; a field that the writer computes: no). C3. No analyzer changes. C4. No summary, sum or session row of existing data changes.
- C5. In Tantivy's schema the change only adds fields at the end; no option of an old field changes; a new field has no fieldnorm (`SegmentReader::get_fieldnorms_reader` errors for a segment with none); **and a new number column is read with the optional call** (`column_opt`): an old segment has no such column, and `u64()` is an error for it.
- Built as: hard links to every file that the two `meta.json` name (a copy where a link fails, flushed: B4); new `meta.json` from Tantivy's `IndexMeta` with the schema of the build; `.managed.json`; the tail. A source that is apart stays apart, and the open of Recover repairs it.

Losing the relink loses only the cheap way; a rebuild is a whole upgrade by itself.

## B7. The tail, and a change of the log form

`wal::read_files` reads the tail of the source, each file with the decoder of its form (L1).

| Record | What the upgrade does | Why |
|---|---|---|
| spans, scores | carried, in the form of the new build, with their numbers | applied by the open of Recover |
| a drop (`DropBefore`) | carried | its effect is a cutoff on a stored value: the same in every build |
| a delete of one trace; a delete by user id, session id or trace ids | carried | a match of whole ids on stored values: the same in every build |
| **a delete by filter** | **not carried, never run.** The report counts it | below |

**A delete by filter in a tail is resolved as an effect, with the rules of the build that took it.** Its effect then was one of two things. (1) The call returned: then it matched nothing, because a delete that matched is in a commit before its call returns (L3, fact 7). Its effect is nothing. (2) The call did not return (the process stopped inside it): then no effect was promised, and the caller has no answer. The upgrade cannot tell the two apart, and it does not have to: in both, running the filter with the rules of the new build can only delete traces that the old build did not promise to delete. In case 2 the delete is not done; the report says "N deletes by filter did not finish: run them again", without their text. (Since D322 a call can return a third answer, the error of its query, refused at its turn. Then a commit holds the number of its record before the call returns, so such a record is never in a tail: the two cases above are still all that a tail can hold.) The text of the filter is not copied into the new log.

The example of the review: a trace with `café`; the old tokenizer keeps it apart from `cafe`; a delete by the text `cafe` returns 0; a stop before the next commit; an upgrade to a tokenizer that folds accents. Version 1 would have deleted the trace. Version 2 deletes nothing.

**Not chosen: run the filter with the old rules.** That needs the query code of each old version, with its tokenizer, on a state that includes the earlier records of the tail: an old writer. **Not chosen: refuse the upgrade.** A delete that matched nothing, followed by a close, leaves its record for the next open: a normal path would then need the old build.

**A change of the log form with no change of the indexes.** The newer build reads the old files by their names, applies them, and writes its new files in the new form under a new ending. The number in the record and in the payloads rises before the first record in the new form is appended. A stop at any point leaves files that each say their form, and an older build is refused by the record.

## B8. The command and the API

- `magpiedb::inspect(path)`: the number, the generation, what this build would do. It reads only.
- `magpiedb::upgrade(path, &Options, &UpgradeOptions, progress)`: B4. `keep_old`, default false.
- `Options::upgrade`: `Never`; `Compatible` (default: an open does a relink by itself, a rebuild is `Error::NeedsUpgrade`); `Any`.
- `magpie-server upgrade --dir <store folder> [--keep-old] [--dry-run]`, with `--tenants-dir`: `--tenant <id>` or `--all`. A server that finds a store that needs a rebuild says which command to run and does not change the store; with tenants, that tenant answers 503.
- The store takes no writes during a rebuild. **Not measured.** The only number: 10 M spans were loaded at 96,373 to 111,075 spans per second (`docs/FINDINGS.md`, the line "Runs of the same binary differ here"); by arithmetic the write part alone is 90 to 104 s. Not a result.
- Free disk for a rebuild: about the live part of the source again, plus the room of the merges. The factor: **not measured**.

## B9. S3

- **The upgrade is local.** The order at the start of a writer: the local door; in each round the door on the manifest; then the probe, the note, the download or the claim (A3); the upgrade by the policy; `Store::open`; the uploader.
- **A local store that is newer than the bucket** (an upgrade, then a stop before the first upload) is the normal state after an upgrade: the build that made it goes on, and uploads. An older build is refused by the local door before it writes the note or a claim (finding 5).
- **The upload hook reads the files of the live generation.** Today it opens `self.dir.join(name)` (`Prepared::attach` in `writer.rs`). The names in a manifest stay names inside a generation, so that after a relink `Uploader::upload` finds every file in its list and uploads only the manifest. After a rebuild every file is new: the whole store is uploaded. **Not measured.**
- **Publish in the bucket** is the conditional create of the next manifest: both `meta.json` of one generation. `wal_seq` goes on (U6).
- **Readers.** A reader of an older build refuses the new manifest at its door, keeps the one it has, and answers until the cleanup removes the objects (`--s3-gc-grace` after the next manifest). So: set the grace longer than a restart of the readers; upgrade the writer; restart the readers inside the grace.
- **The restore of an old commit point with a newer build:** the door on the manifest says "an older number that this build takes"; the download makes a store of that number; the local upgrade runs. No second way.
- **The restore, the whole order** (finding 3; built in gate D of part A): make the mark and flush it and the folder BEFORE the first download; each file flushed (as today); both `meta.json`; flush `traces/`, then the store folder; the record (atomic); flush the folder; remove the mark; flush the folder.
- **Undo** (B10): after an undo with no later write the folder is not behind the bucket, and `prepare` takes it (it refuses only a lower `wal_seq`). With later writes the folder is behind and is refused, as every folder that is behind: upload it to a prefix with no store.

## B10. Downgrade

- **Until publish the source is not touched.** Stop the upgrade, start the old build: the store is as it was. A folder `gen-N+1` may be left: remove it (release 1 does not).
- **After publish, only with `keep_old`:** `undo_upgrade` puts the record back. Every write after the publish is lost; the call says how many records and needs a flag.
- **Not promised:** an older build never reads a newer generation; there is no conversion back; with the default options a relink at an open is one-way.
- A kept old generation holds text of users deleted since: `purge_deleted` removes it first and says so.
- A patch release never changes the number.

## B11. Privacy and masking

`Store::replay` is a third way into the index (D77 names two). It is allowed because it takes spans and scores out of a store, where their text is masked. It is `pub(crate)`, and only the upgrade calls it. **The tail is not "masked text" in every record:** a delete holds what the caller gave (A6). So the upgrade copies no delete by filter (B7), and a delete by ids is copied as it is. An upgrade makes one new place with text: the new generation folder.

## B12. Tests, when part B is planned

By name, from version 1, with the changes of the review: `identity_rebuild_gives_the_same_store` (in the model test, **with copies of different content**); `rebuild_of_a_store_apart_equals_its_open` (three cases); `a_delete_by_filter_in_a_tail_is_not_run` (the `café` case, with a test-only tokenizer); `the_tail_passes_the_recovery_of_the_new_build_before_publish`; `a_rebuild_masks_nothing_and_prices_nothing`; `the_source_is_untouched_until_publish`; `publish_flushes_in_order` (counted flushes, an error at each step); `a_restore_flushes_in_order`; `files_of_two_log_forms_after_a_stop`; `relink_keeps_every_answer`, before and after a merge of an old with a new segment; `an_older_build_is_refused_after_a_local_upgrade_with_no_upload`; `magpie-stress upgrade-crash` (a kill at every state). The fixtures: `apart-drop`, `apart-delete`, `nolog`, `pieces`.

## B13. What must be measured before a promise (all OPEN, all "not measured")

On the 10 M span store of the scale harness: a rebuild (the time of each state, spans per second, peak memory by `phys_footprint`, peak disk); the same with pieces; a relink against the number of files; the first upload after a rebuild; the time a store takes no writes, and what an OpenTelemetry sender does in that time; how long a second build after a crash takes.

---

## Not covered, backlog (ANU-81)

One line each. No mechanism.

- Gate T, the work for a run of k copies of one key: `get_trace` (and `least_copy`) makes the keys of the copies again for each place, k(k+1)/2 keys with the export line of each (the review of gate T, by reading the code). The pages of a list make each key once (`order_copies`). Not measured; Linear ANU-81.

- Gate T, the limit of "starts with" first (D142): copies of one span id whose texts are equal in their first 200 characters and differ after can give a long preview of either copy, by the order of the index.
- Gate T, `export` (open question 8): copies with one start come in no promised order; an export and an import keeps one copy of such a pair, which one is not promised (`import.rs`).
- Gate T, the root filter (`root_join`) and the root attributes of a sum of scores (`RootValues`) take every copy of the root span id (of the earliest that meet a filter; every copy's attributes), not the copy that the summary took. A function of the documents, so no order dependence; another rule than the summary's.

- A store of a build before release 1 (schema 12 and lower, without a record): `export` with that build, `magpie-server import` with the new one.
- A log record of 124 to 126 levels, and a span of more than 64: only a build before the depth rule made them; release 1 takes 64 (`json::MAX_JSON_DEPTH`).
- Fixtures of schema 9, 10 and 11 moved by hand: formats that were never published.
- An undo with no later write is taken by `prepare` (equal `wal_seq`): nothing is lost; the words of B9 are right, version 1 was not.
- A relink that adds a number column: readers of that column need `column_opt` (C5).
- `text_bytes` and `spans` of the payload are not the same after a rebuild: sizing only.
- `Index::validate_checksum` checks managed files that `meta.json` names, not every file.
- A delete by filter whose call did not return before an upgrade is not done; the report says so (B7).
- A store or a record changed by hand; a file in `wal/` put there by hand.
- Writes during a rebuild; a build taken up again after a crash; a rebuild of `traces/` alone; a conversion back.
- A reader of a newer build on an older store; tenants with S3 (not built today).
- Windows, and file systems where a lock, a rename, a link or a flush is not what it is on a local disk (D97).
- A Tantivy that no longer reads the format of a supported source.
- A second kind of number (features).
- A real power cut on APFS and on Linux for the order of B4 and B9.

## Decisions for PLAN.md when part A is built

1. The copy order (the fact part, the kept texts, the export line); on an equal key the summary takes the smaller copy; the long preview takes the copy whose text starts with the kept preview; no match is an error. No format change.
2. One compatibility number (`SCHEMA_VERSION`), in the record `store.json` and in both payloads; release 1 opens R and nothing else.
3. The door: before any change, on every way in, also in `prepare`, `restore` and the reader; a new store only in an empty folder.
4. The form of a log file is its name: 20 digits and an ending; a name of 20 digits with an ending that the build does not know stops the open; a later form keeps the digits and changes the ending.
5. A delete that changed something is committed before its call returns.
6. The three release fixtures and the test `a_later_build_keeps_the_release_fixtures`; an expected answer changes only by a decision.

## Open questions for a review

1. **The walk of the long preview to the last segment** is the one cost of gate T in a store with no copies. If it can be measured, the stop rule ends the exact form of rule 1. Is "starts with" alone, with its limit (copies equal in 200 characters), acceptable then?
2. **Two writers of one order.** The writer compares facts and kept texts; a reader compares stored documents. One function serves both, and the model test holds them together. Is there a field of the fact part that the two paths do not give with the same value (`tags` is left out for that reason)?
3. **The number in two places** (the record, the payloads), with the rule "the record is never below a payload". Is there a path of release 1 where a payload could be above the record?
4. **The probe object** of `prepare` is written after the first manifest passed the door. On an empty prefix there is no manifest: the probe is then the first write, with only the local door before it. Right?
5. **L2** stops an open for a name of 20 digits and another ending. Can anything but a later build make such a name (an editor's copy, a backup tool)?
6. **A delete by filter in a tail is dropped at an upgrade** (B7). The proof stands on L3. Is there a path where a delete that matched returns before both commits?
7. **Three fixtures.** Is `apart` after a plain commit enough for release 1, or must a drop and a delete that are apart be release fixtures too?
8. **`export` keeps its order** (A2, rule 3): an export and an import of a store with copies of one start keeps one copy, which one is not promised. Is a line in the docs enough?
9. **Summaries in `expected-traces.jsonl`:** a later build that changes a summary rule on purpose must change an expected file by a decision. Is that the contract that is wanted?

## What I did not check

- **The reproducer of the pieces review** and my shorter form of it: not run. That Tantivy gives `stored_texts` the larger segment first is the review's reading of `segment_updater.rs`; I did not read it. So the test runs both orders.
- **The order of `tags`** from a column (`term_ords`) against the order that the caller gave: not read. So `tags` are not in the fact part.
- **The cost of a look in the word list of a segment** for a trace id that is not there: not measured. It decides the stop rule of gate T.
- **`Running::summary` for a source that is not named** (the root, or a copy of the root span id that the input pick took): read; the mirror of it in the reader (A2, rule 1, step 4) is a design, with no code to check it against.
- **`Least::remove`** (`trace.rs`) with the number in the key, for copies that go together: read only in part.
- **`Store::trace_spans`** (`count_and_page` in `query.rs`): how it orders copies with one key was not read.
- **`bench/SPEC.md`:** whether a check of the benchmark names a rule that the copy order changes. Read: Q13, Q22, Q23; their ties do not name copies.
- **Tantivy:** the merger for a segment that lacks a field (the review read it: `inverted_index_plugin.rs`, `columnar/merge/mod.rs`, `store/plugin.rs`; I did not); the form of `meta.json` across Tantivy versions.
- **`crates/server/src/tenants.rs`**, the bindings (Node, Python): not read.
- **The cleanup (`gc`) of the S3 writer:** not read.
- **Nothing was run.** No number in this document is a result.
