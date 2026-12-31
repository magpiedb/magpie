# Design: a store of an older format opens in a newer build, with no export and import (ANU-73, ANU-118). Version 3

**Status: part A is BUILT (gate T 2026-12-02, F66; gates D and F 2026-12-03, F76, D250 to D255; see "Built" in each gate). Part B: gates L and R are built (2026-12-12, F135, F136), and gates N and C (2026-12-12, F143, F144: the command, the server, the packages), and gates S and M with the 12 points of the last review (2026-12-13, F161 to F163, D619 to D635). Not built: the relink.** Part A below is the text of version 2.1 as it was written (design date 2026-12-02, base `00c2c58`); where the code differs, the "Built" notes say so. Part B is version 3 (2026-12-11, ANU-118, base `a585f1a0`): written again for the code of today, with its gates in build order. Every statement about the code names its file and function, read on the base commit of its part. Every time, size and memory number is **not measured**.

**The document has two parts, with a hard line between them.**

- **Part A, before the first public release:** only what a published build fixes for ever. Three small changes: the tie rule (first, on its own), the door with the rule of the write log, the fixtures. **This is what gets built now.**
- **Part B, the upgrade in place (ANU-118):** generations, the upgrade itself, the command, tenants, S3, going back, disk room, the gates. Release 0.1.0 is published, so stores of format 14 exist. **The gates of part B are in B12: L, R, N, C, S, M.**

**Version 3.1 (2026-12-11):** the findings of the independent review of version 3 ("FIX first, then GO"; no crash point that loses an accepted write was found) and the owner's three decisions are worked in: section B17 lists each finding, what the code says, and where the text changed. The relink is NOT built in gate N.

**Version 3 (2026-12-11):** part B is written again (B0.1 lists what changed since 2.1); part A is not changed. Decisions `D512` to `D525` in `docs/PLAN.md` (PROPOSED). Version 2.1: `git show a585f1a0:docs/DESIGN-UPGRADE.md`.

**Version 2.1 (2026-12-02):** the tie rule (A2, gate T) is done again with NO format change: schema 11 stays, no column, no stored value, no payload field. Two small changes to the door (the names in `wal/`; the flush order of the S3 restore is built in gate D). The rest is version 2.

Version 2: `git show 3a51e82:docs/DESIGN-UPGRADE.md`. Version 1: `git show ca2bec5:docs/DESIGN-UPGRADE.md`.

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
6. **Part B (version 3):** a newer build makes a new generation next to the old files (`gen-N/`), checks it, and publishes it with one atomic replace of the record. Two kinds of build: a rebuild from the stored documents, and a relink for a compatible change. An explicit command by default; the old files stay as the go-back copy until `--finalize`.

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
| generation | part B only: one complete set of the files of a store. Generation 1 is in the store folder itself; a later one in a folder `gen-N` |
| live folder | part B only: the folder of the generation that the record names |
| source | part B only: the generation that an upgrade reads |
| go-back copy | part B only: the old generation, kept after publish until `--finalize` |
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

# PART B. The upgrade in place (ANU-118). Version 3

**Built: gates L, R, N and C (2026-12-12), S and M (2026-12-13), and the relink (2026-12-29, with the first real format step, 14 to 15: D-pack-fs-1 to D-pack-fs-4, F231).** The text below is the design as it was written; the "Built" notes say where the code differs.** Version 3 (2026-12-11) is part B of version 2.1 brought to the code of today (`a585f1a0`, store format 14, release 0.1.0 published from `057a1bcc`, tag `v0.1.0`) and made buildable: the gates are in B12, in build order. Every statement about the code names its file and function, read on `a585f1a0`. Every time, size and memory number is **not measured**. The decisions are `D512` to `D525` in `docs/PLAN.md` (PROPOSED).

Part B of version 2.1: `git show a585f1a0:docs/DESIGN-UPGRADE.md`.

**The design in ten lines.**

1. An upgrade builds a whole new copy of the store, a **generation**, in a folder `gen-N` inside the store folder. The old files are not touched.
2. It checks the new generation against the old one (counts and a sum of hashes), applies the tail of the write log with the normal open, and then **publishes** with one atomic replace of `store.json`.
3. A crash before the replace leaves the old store. A crash after it leaves the new store. There is no state in between.
4. An older build refuses the store from the replace on (the number and the field `generation` in the record). Before the replace it opens the old store as it was. Release 0.1.0 does both today (B0.3).
5. The old files stay in the store folder as the "go back" copy until `upgrade --finalize`. `upgrade --undo` puts the old record back.
6. The upgrade is an explicit command by default (`magpie-server upgrade --check`, then `upgrade`). `--upgrade auto` does it at the open, for a laptop.
7. Two kinds of build: a **rebuild** (every span and score is read from the old generation and written by the new build) and a **relink** (hard links and a new `meta.json`, for a change that only adds fields).
8. Tenants are upgraded one store at a time. A mixed folder is a normal state.
9. With S3 the upgrade is local. The first upload after it puts a new manifest and new objects in the bucket. Readers of the old build keep the old manifest until the cleanup.
10. It is built and tested before a real format change exists: a rebuild to the SAME format in the normal build, and a test-only format 15 behind a test feature.

## B0. What changed since version 2.1, the facts of today, the proof, the research

### B0.1 What changed since version 2.1

| Version 2.1 said | Today (`a585f1a0`) | Version 3 |
|---|---|---|
| "At the first format change after launch. No gate is planned" | Release 0.1.0 is published; stores of format 14 exist; ANU-118 asks for the upgrade | Gates L, R, N, C, S, M (B12) |
| The number is 11 (then 12) | `SCHEMA_VERSION` is 14 (`span.rs`): 12 took fieldnorms and terms of number fields away (D210), 13 two word lists (D282), 14 packed `.idx` and `.pos` (D-s2-1). Tantivy's `INDEX_FORMAT_VERSION` is still 7 (`door.rs`, test `the_numbers_of_tantivy_and_of_the_store_change_together`) | The three past changes are the examples of the step table (B2): each would have been a rebuild |
| "Every field of a span is in its stored document" (`Span`: 29 fields, the same count today) | True only for a store with no pointer. The schema has 101 field names (`span.rs`, `mod f`), 15 of them for pieces (`agent-pieces.md`). With `Options::pieces` (`--pieces` of the server; off by default, `store.rs` `Options::default`) a text of a span can be a POINTER to pieces that another span document owns (`owners.rs`, `Texts`). The whole text is read through the resolver of owners, as `Export` does | B5: the source is read with the read path of `Export`, never `get_first` on a text field. A fixture `v14-pieces` (gate N) |
| The upgrade makes its own "go back" rule; no backup exists | `backup.rs` (ANU-114, D425 to D431): a copy of the last commit from open files, the mark `backup-unfinished`, the flush order of D427, the check by a read-only open | B4 takes its order, its mark pattern, its room check and its last check. It is NOT the go-back copy of an upgrade (B10 says why) |
| `door::look` reads the record, the mark of a download, both payloads | It also refuses a folder with `backup-unfinished` (`door.rs`, `unfinished_backup`), and reads the names in `wal/` (`wal::refuse_other_forms`) | B3: the door of a build that knows generations reads the record first, then the live folder |
| "A server that finds a store that needs a rebuild ... with tenants, that tenant answers 503" (not checked against `tenants.rs`) | `Tenants::get` (`crates/server/src/tenants.rs`): an open that fails for another reason than room or threads answers 503 with the error of the open. `local.rs` `Local::open`: a store that does not open for another reason than room stops the start | B14 and B8: the same two places get a fixed text that names the command |
| A full disk was not designed | The reserve (`space.rs`, D-FULL-a to h, F98): `Options::min_free_bytes`, `Store::room`, the merge room, `open_room` | B15: the room check before the build; the build store keeps the reserve by itself |
| A delete by filter in a tail: two cases (returned with no match; did not return) | A third answer exists since D322: refused at its turn. Then a commit holds the number of its record before the call returns (`Writer::delete_traces`, `Deleted::Refused`), so it is never in a tail | B7 keeps the two cases. Read again: the argument holds |
| `magpie_s3::restore` writes the record of this build (`internals::write_record`) | The same today (`crates/s3/src/writer.rs`, `restore_done_locked`) | B9: a restore of an older manifest writes the number of the MANIFEST, then the local upgrade runs |
| The uploader opens `self.dir.join(name)` | The same (`writer.rs`, the hook in `attach`: `File::open(dir.join(&n))`; keys are `seg/<writer id>/<name>`) | B9: the uploader gets the live folder for files and the store folder for its note |
| "Tenants with S3: not built" | The same: `--s3 works with one store (--dir), not with --tenants-dir` (`crates/server/src/main.rs`) | No design needed |
| Tests "when part B is planned", by name | The patterns exist now: `testing::BACKUP_ABORT_AT` and `MAGPIE_BACKUP_ABORT_AT_STEP` (a crash after each step), `magpie_s3::testing::STEPS`, `tests/compat.rs` (every file hashed before and after), the fixtures | B12: each gate names its tests on these patterns |
| Version 2.1 guessed that a segment with no column of a new field is an error for `u64()`, from reading | Run (B0.3, probe lines A4 and A5) | C5 of B6 is now a measured fact |
| The publish order asked for a flush of `gen-N+1/wal/` | The same; and since D-s2-10 a new segment file ends with `release_slack` (`dir.rs`), on files that no `meta.json` names yet | No change: a relink never changes a named file |

### B0.2 What the code does today (the facts that part B stands on)

Read on `a585f1a0`. The numbers F1 to F13 of section 1 are of 2026-12-02; these are the same facts today.

1. **A build opens only its own number.** `door::check_record` (`door.rs`): `n == SCHEMA_VERSION` or `version_error`. `store::payload_seq`: the same for a commit payload. `check_schema` (`store.rs`): the schema JSON of the index must be the schema of the build. `Manifest::check` (`crates/s3/src/lib.rs`): `internals::check_commit` on both `meta.json` of a manifest.
2. **The record refuses a field it does not know.** `door::Record` has `#[serde(deny_unknown_fields)]`. The unit test `the_record_is_one_line_of_json` asks that a record with `"generation":2` is an error that names the field. Both are in the source of the tag: `git show v0.1.0:crates/core/src/door.rs` (lines 32 and 174).
3. **The order of a writer open** (`Store::open_how`, `store.rs`): `WriterLock::acquire`; `door::look`; `wal::refuse_damaged`; `wal::empty_spool`; the record of a new store; `open_index` or `create_index` for both indexes; `remove_unfinished` (first call, no Tantivy lock); the index writers; `Wal::open`; `remove_unfinished` again; `Writer::repair` when `trace_seq > span_seq`; the replay; the commit of the replay.
4. **A read-only open takes no lock** and writes nothing: the door, `refuse_damaged`, then `Store::read_only` on `IndexDir` (`open_how`, the branch `opts.read_only`).
5. **Files that an open of 0.1.0 removes by itself:** segment files (a name of 32 hex digits) of the index folder that the `meta.json` does not name (`remove_unfinished`); log files that the last commit covers (`Wal::open`); the files of `spool/` (`empty_spool`); Tantivy's own garbage collection removes only names of its `.managed.json`. No code removes a folder it does not know. Run: B0.3, probe lines B1 and B2.
6. **A tail is applied by number.** `Wal::open(store_dir, committed_seq, ..)` reads the files of `wal/` in name order (`read_files`): a record with a number at or under `committed_seq` is passed over; a cut or damaged record ends its file; a gap in the numbers stops the replay; a whole record that cannot be read stops the open.
7. **A store that is apart** (the traces index a commit ahead): `Writer::repair(trace_seq)` takes the traces commit back from the `Undo` of the commit record (`traces`, `rows`, `score_keys`, `old_scores`, `sessions`), or finishes it: `finish_drop` for `drop_before`, `finish_delete` (`store/delete.rs`) for `delete`. A read-only open of such a store fails after 10 s (`Follow`).
8. **A commit is two `meta.json`**, each written by Tantivy through `IndexDir::atomic_write` (`dir.rs`: a temporary file, a flush, a rename, a flush of the folder). Named files never change (`CommitPoint::files`).
9. **The backup** (`backup.rs`, `backup_keeping`): the door on the source; `snapshot` (both `meta.json` at one number, every named file open); `all_committed` (refuses a tail with no writer running, D431); `room` (`needs`: the bytes, a sixteenth more, 1 MiB; the reserve of the store on the same volume); `Target::claim` (the mark, flushed); `copy`; the record; the mark goes; a read-only open counts spans and traces. `Steps::step` is the crash switch.
10. **The owner of a store in the server**: one local store is a `local::Local` (it opens the store again after a failure, read-only when there is no room); the tenants are `Tenants::get` (one store per tenant, opened at its first request, closed when idle; `open_all` once an hour for retention).
11. **The S3 writer** (`prepare`, `writer.rs`): the local door; in each round the door on the newest manifest; the probe; a folder that is behind the bucket (`local < m.wal_seq`) is refused; an empty folder downloads (`restore_locked`); the claim (`put_manifest`); then `Store::open` by the server; `attach` uploads each commit; `gc` deletes old manifests and objects after `gc_grace`.
12. **The S3 reader** (`reader.rs`): `Reader::open` and `Reader::update` ask `Manifest::check`; a refused manifest is never shown.
13. **Tantivy 0.27.0** opens index formats 4 to 7 (`src/lib.rs`: `INDEX_FORMAT_VERSION` 7, `INDEX_FORMAT_OLDEST_SUPPORTED_VERSION` 4; the check is `Footer::is_compatible` in `src/directory/footer.rs`, asked for each file that has a footer). Its own tests open an index of format 6 and of format 7 (`src/compat_tests.rs`, `tests/compat_tests_data`). `Index::open` takes the schema from `meta.json` (`src/index/index.rs`, `load_metas`), so a build can open an index with a schema that is not its own, if it does not ask `check_schema`.

### B0.3 Proof runs (2026-12-11)

A throwaway program, not committed: `/tmp/anu118/probe/src/main.rs` (a crate with `magpiedb` of this checkout as a path dependency and `tantivy =0.27.0`). The build ran on `a585f1a0`. It is the code of `main`, format 14, NOT the published binary of 0.1.0: the same runs with the published binary are the first test of gate N.

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
cd /tmp/anu118/probe && CARGO_TARGET_DIR=/tmp/anu118/target ~/magpie-work-notes/slot.sh nice -n 10 cargo build --release
/tmp/anu118/target/release/probe /tmp/anu118/work <checkout>/testdata/stores            # the new field has no fieldnorms
NORMS=1 /tmp/anu118/target/release/probe /tmp/anu118/work <checkout>/testdata/stores    # one new field has fieldnorms
```

**Part A of the probe: Tantivy 0.27.0, fields added at the end of a schema.** An index with a text field (no fieldnorms) and a number column gets 100 documents and a commit. Then only `meta.json` changes: three fields at the end of its schema (a number column `extra`, two text fields). The index is opened again, 50 documents with the new fields are added, and the two segments are merged.

```
A0 INDEX_FORMAT_VERSION 7 oldest supported 4
(the third new field, extra_norm, has fieldnorms: false)
A1 open with the longer schema: ok, 5 fields; segment files: no file changed
A2 old segment, term of an old field: Ok(100)
A3 old segment, term of the new text field: Ok(0)
A4 old segment, fast_fields().u64("extra"): ERROR Schema error: 'Field `extra` is missing or is not configured as a fast field.'
A5 old segment, fast_fields().column_opt::<u64>("extra"): ok, is_some = false
A6 old segment, get_fieldnorms_reader(extra_norm): ERROR Schema error: 'Field norm not found for field "extra_norm". Was the field set to record norm during indexing?'
A7 old stored document: {"body":["old words here"],"n":[5]}
A8 commit of new documents: Ok(152)
A9 two segments: here=Ok(150) old=Ok(100) fresh=Ok(50) fresh(norm)=Ok(50)
A10 merge of the old and the new segment (2 segments): ok, Some(150) docs
A11 after the merge: segments=1 here=Ok(150) old=Ok(100) fresh=Ok(50) fresh(norm)=Ok(50)
A12 merged column extra: 50 of 150 documents have a value
```

The same with fieldnorms ON for one new field (`NORMS=1`): A1 to A9 are the same, and then

```
A10 merge of the old and the new segment (2 segments): ERROR Schema error: 'Field norm not found for field "extra_norm". Was the field set to record norm during indexing?'
A11 after the merge: segments=2 ...
```

So: a field added at the end is safe for an old segment when it has no fieldnorms; a term query of it finds nothing there; its column must be read with `column_opt`; a merge of an old and a new segment works. With fieldnorms the first merge fails. This is condition C5 of B6, now run.

**Part B of the probe: this build and a copy of `testdata/stores/v14-clean` with things of a later layout in its folder.** Every file of the folder is hashed before and after (the empty lock file is not compared).

```
B1 read-only open with gen-0000000002/ and upgrade.json: ok, 16 spans; no file changed
B2 writer open, commit, close: ok, 16 spans; gen folder files kept: 2; upgrade.json kept: true; no file changed
B3 backup of that folder: ok, 16 spans, 56 files; names in the copy that are not of the commit: []
B4 record with compat 15, writer open: refused: ... format version 15, and this build of magpiedb reads format version 14 only. A later build of Magpie wrote ...; no file changed
B4 record with compat 15, read-only open: refused: (the same); no file changed
B4 record with compat 15 and a generation, writer open: refused: ... this build cannot read it (unknown field `generation`, expected `format` or `compat` ...; no file changed
B4 record with compat 15 and a generation, read-only open: refused: (the same); no file changed
B4 record with compat 14 and a generation, writer open: refused: (unknown field `generation`); no file changed
B4 record with compat 14 and a generation, read-only open: refused: (the same); no file changed
B5 record 14, no index in the root, files in gen-0000000002/: writer open OPENED with 0 spans (a new empty store); new .managed.json, new meta.json, new traces/..., new wal/00000000000000000001.log
```

So, for a build of format 14: a folder `gen-0000000002/` and a file it does not know in the store folder change nothing and are not removed (B1, B2); a backup does not copy them (B3); a record with a higher number or with the field `generation` is refused with no byte changed, also with a file in the spool (B4). And B5 is the case that the field prevents: a record that says 14 with the live files only in a generation folder would be opened as a NEW EMPTY store. So a store whose live files are in a generation folder always has the field `generation` in its record (U8).

### B0.4 How other stores upgrade a format in place (public docs and open code, read 2026-12-11)

| Store | What it does | Taken | Not taken |
|---|---|---|---|
| PostgreSQL `pg_upgrade` ([docs](https://www.postgresql.org/docs/current/pgupgrade.html)) | A new cluster next to the old one. Modes: copy (the old cluster is not changed and can be started again), `--link` (hard links: fast, but once the new cluster has started the old one is not safe to use), `--clone`, `--swap`. `--check` runs the checks only, on a live old cluster. The old cluster is deleted by a script the user runs | The new copy next to the old one; `--check` that only reads; the user ends the old copy by a command; hard links for the cheap kind, with the old copy still whole because our files never change | A second data folder that the user must name and switch to: tenants are named by their folder, and a store folder is often a mount point. `--swap` |
| SQLite ([format changes](https://www.sqlite.org/formatchng.html), [file format](https://www.sqlite.org/fileformat2.html)) | The format has not changed in an incompatible way since 2004. The header has a write version and a read version: an older build refuses or opens read-only when they are higher | The goal: change the format rarely. A number that an older build reads before anything else (the door, built) | "Never change it": the number went from 11 to 14 before release 0.1.0 (D210, D282, D-s2-1), and the disk work is not at its end |
| Lucene `IndexUpgrader` ([javadoc](https://lucene.apache.org/core/10_3_0/core/org/apache/lucene/index/IndexUpgrader.html), [MIGRATE.md](https://github.com/apache/lucene/blob/main/lucene/MIGRATE.md)) | A newer Lucene opens an index of older majors while `MIN_SUPPORTED_MAJOR` allows; old segments are written again by normal merges, or at once by the upgrader (a forced merge). The creation version of an index never changes, and a build refuses one that is too old (`IndexFormatTooOldException`): reindex | One constant for the oldest number a build takes, raised only by a decision (B2). Old and new segments in one index for the cheap kind (the relink) | Segment-by-segment upgrade through merges for every change: Magpie's summaries, sums and trace numbers are made from spans by the writer, and a tokenizer change makes old and new segments answer a query differently (U7) |
| Elasticsearch ([prepare to upgrade](https://www.elastic.co/docs/deploy-manage/upgrade/prepare-to-upgrade)) | An index made before the previous major must be reindexed or made read-only before the upgrade; an assistant lists what blocks it | `--check` lists every store and what it needs before anything changes | A rule "one major back only" for now |
| Tantivy 0.27 (source, B0.2 fact 13) | Reads index formats 4 to 7; refuses others at the footer of a file | The pin test of the two numbers (built). A Tantivy that no longer reads a supported source needs a rebuild through the old reader: on the list | |
| RocksDB ([compatibility](https://github.com/facebook/rocksdb/wiki/RocksDB-Compatibility-Between-Different-Releases)) | A newer release opens every older database. An older release opens a newer one while no new feature is on. New table formats are an option (`format_version`) that the user raises | The idea of "nothing changes until asked": explicit by default (B8) | Forward compatibility of an older build with a newer store: Magpie's older build refuses, always |
| etcd ([downgrade 3.6](https://etcd.io/docs/v3.6/downgrades/downgrade_3_6/)) | A downgrade is one minor version at a time, enabled by a command, after a snapshot | Going back is a command of its own, with a check before | A conversion down |
| CockroachDB ([upgrade](https://www.cockroachlabs.com/docs/stable/upgrade-cockroach-version)) | A major upgrade must be FINALIZED. Before that, the old binary can come back. By default it finalizes by itself; a setting keeps the way back open | Finalize as its own step; before it, go back is possible (B10) | Auto-finalize as the default of the explicit command |
| HDFS ([rolling upgrade](https://hadoop.apache.org/docs/stable/hadoop-project-dist/hadoop-hdfs/HdfsRollingUpgrade.html)) | Upgrade, then `-rollingUpgrade finalize`; rollback restores the state before the upgrade and loses what came after | The words of `--undo`: writes after the upgrade are lost, and the command says how many | |
| ClickHouse ([updates](https://clickhouse.com/docs/operations/update)) | Upgrades at start with no command. A downgrade works "if you have not started to use any of the new features" | Nothing: it is the model we do not follow | A way back that depends on what was used since |

## B1. The invariants

- **U1.** The door: A-I3, for every build.
- **U2, one live generation.** At every moment, also after a crash or a power cut at any point, the record names one generation, and that generation is whole and on the drive.
- **U3, the source is not touched** until `--finalize`. Not by the build, not by publish, not by the new store that runs after it.
- **U4, nothing is lost.** The live spans of the new generation are those of the source as a multiset; the scores are the same set. Every record of the tail that an open of the source would apply is applied, **but for a delete by filter when the step changes what a query means** (B7). One answer is not promised to stay: the long preview of copies of one span id whose texts are equal in their first 200 characters (the limit of D142, backlog): it can come from the other copy after a rebuild, as after a merge.
- **U5, no new text.** An upgrade writes no text that the source does not hold, and only into the new generation. It never runs a mask, a price table or the depth rule.
- **U6, numbers only go up:** the commit number (`wal_seq`) and the record numbers. (Not the generation: `--undo` takes it back. So a reader must not tell stores apart by `wal_seq` alone: B4, "A read-only store".)
- **U7, no mixed store** after a rebuild: every document of the live generation was written by one format. (A relink is the one exception, by its conditions C1 to C5.)
- **U8, the field says the layout.** A store whose live files are not in the store folder itself has `generation` in its record. No build writes a generation folder as the live one without it (B0.3, probe line B5).
- **U9, an older build never changes an upgraded store.** From publish on, every build that does not know the number or the field refuses at its door.
- **U10, a generation folder is not a store folder.** It never holds a `store.json`, a `.magpie-writer.lock`, or a mark. The lock and the record of a store are in the store folder only. So `Store::open(<store>/gen-N)` is refused by the door ("files and no store.json") before and after publish, and can never be a second writer of the store.

## B2. The number, and the step table

Still one number (`SCHEMA_VERSION`). The newer build has a table, `upgrade::STEPS`: for each step of the number (14 to 15, 15 to 16), what a store needs:

| Kind | What it is | Example from the past |
|---|---|---|
| `Rebuild` | every span and score is read and written again | 11 to 12 (fieldnorms and number terms gone), 12 to 13 (two word lists gone), 13 to 14 (packed files) |
| `Relink` | hard links, a new `meta.json`; only when C1 to C5 of B6 hold | none yet |

and two flags per step. `queries_change`: a query of the new build can give another answer over the same documents (a tokenizer, a rule of exact fields). Then no delete of the tail that runs a query is run from the old record: a delete by filter, and a delete by user id, session id or trace ids too (they are term queries, `store/delete.rs` `matching`); B7. `rules_change`: `Span::rules` or `Score::normalized` of the new build refuse or change something that the old build took. A rebuild never asks the rules for a span of the source (B6); the flag names the steps whose test must show an old span that the new rules refuse, carried as it is. Over several steps the heaviest kind counts, and `queries_change` is true when it is true for one step. **There is no kind "nothing"**: a step that changed nothing would not have raised the number.

- `OLDEST_SOURCE` is one constant: the oldest number that this build upgrades. It is 14 (the first published format) and it rises only by a decision in `docs/PLAN.md`, when keeping the reader of an old format costs too much. Below it the error names the release to use in between.
- A file-level change like 13 to 14 could have a third, cheaper kind (each file written again, no document read). Not designed: a rebuild covers it. On the list.
- A second kind of number (features) is added on the day two optional things exist that a build can know one without the other. Not now.

## B3. Generations, and the two layouts

- A store that was never upgraded is "generation 1": its files are in the store folder itself. Its record is `{"format":"magpie-store","compat":14}`, as today. **New stores, backups and S3 downloads of every later build keep this layout** (the root layout). Only an upgrade in place makes a generation folder.
- An upgrade builds `gen-0000000002/` in the store folder: the span index, `traces/`, `wal/`, `spool/`.
- Publish replaces the record: `{"format":"magpie-store","compat":15,"generation":2}`.
- **The live folder** of a store is the store folder (no field) or `gen-<10 digits>` (the field). One function, `door::live(store_dir)`, gives it, and every code path that joins a file name onto a store folder goes through it. The list of those paths today (to be made complete in gate L by a search, not from this list): `Store::open_how` (both index folders, `Wal::open`, `empty_spool`, `refuse_damaged`, `remove_unfinished`, `Space::new`), `door::look` (both `meta.json`, `wal::refuse_other_forms`), `backup::snapshot` and `backup::all_committed` (`wal::records_after`), `Store::disk_bytes`, `space::open_room` (`log_and_unfinished`), `merge::segment_bytes`, `internals::open_index` and `store_folder_of`, `Store::repair_only`, and in `crates/s3/src/writer.rs` the hook in `attach`, `local_seq`, `has_store` in `prepare` (it looks for `meta.json` in the folder) and `is_empty`, `magpie-server backup`, the bench and stress tools that open an index folder.
- **What stays in the store folder itself, in both layouts:** `.magpie-writer.lock`, `store.json`, the marks `s3-restoring` and `backup-unfinished`, `s3-writer.json`, `s3-writer.lock`.
- **One rule for leftovers:** a writer open of a build that knows generations, after the door and under the writer lock, removes every `gen-*` folder with a number ABOVE the live one. A folder that cannot be removed is an error that names it (D106). It never removes the old files in the store folder or a `gen-*` folder BELOW the live one: those are the go-back copy, and only `--finalize` removes them (B10).
- **A path that reads the store folder of a generation store finds a WHOLE OLD STORE there** (the go-back copy), so it reads wrong numbers with no error: `space::log_and_unfinished` takes a missing file as 0 and a present one as the truth; `local_seq` would read the old commit number. Gate L tests with a decoy store in the root for that reason.
- **What an older build sees** is in the table of B4.

**Not chosen:**

- **A switch of the two `meta.json` in place** (two renames; `remove_unfinished` of an older build deletes the new files). As in version 1.
- **A rename of the store folder** (often a mount point; tenants are named by it). As in version 1.
- **Build in a staging folder, then move the files into the store folder under a mark** (the layout would stay one). It needs one rename for each file (F125 estimates 4,800 names in a store of 1 B spans; not counted), a list on disk to go on after a crash, and a crash state for each rename. The generation folder is one rename. The cost of generations is the function `door::live` in every path: gate L proves it with the whole test suite in the generation layout.
- **An atomic swap of two folders** (`renamex_np(RENAME_SWAP)` on macOS, `renameat2(RENAME_EXCHANGE)` on Linux): not on every file system, not for a mount point.

## B4. The upgrade: every state

One process, with the writer lock of the store folder (`WriterLock::acquire`) from the first step to the last. So no writer of any build runs on the store, and a second upgrade is refused at the lock.

| State | On disk | A crash here leaves | A build of 14 (0.1.0) then | The new build then |
|---|---|---|---|---|
| 1. Inspect | nothing new | the source | opens the source | starts again |
| 2. Prepare | `gen-N+1/`, empty, flushed | the source and an empty folder | opens the source; does not touch the folder (B0.3, probe lines B1 and B2) | removes the folder (leftover rule), starts again |
| 3. Build | `gen-N+1/` fills | the source and a part of a generation | the same | the same |
| 4. Verify | nothing is written | the source and a whole generation that is not live | the same | the same |
| 5. Recover | the tail is in `gen-N+1/wal/`; a normal open of `gen-N+1` applies it and commits | the same | the same | the same |
| 6. Publish | the record is replaced (one rename) | before the rename: as above. After it: the store is `gen-N+1`, and the old files are the go-back copy | before: opens the source. After: **refused at the door** (the number; the field), no byte changed (B0.3, probe line B4) | before: starts again. After: opens `gen-N+1` |
| 7. Finalize (only by `--finalize`, B10) | the old files go, `meta.json` of the old span index first | a part of the old files, with no `meta.json` | refused (the record) | opens `gen-N+1`; the next `--finalize` removes the rest |

- **No build is taken up again after a crash.** It starts again from the source (U3). The cost: a crash at 90% of a long rebuild loses the work. Accepted; "a build taken up again" is on the list.
- **A build of 14 that opens the source before publish may WRITE to it.** That is right: the source is the store until publish. The new build then starts again and reads the new state. Both run under the writer lock, so never at the same time.

**Inspect** (it only reads; `--check` is this state alone, with no lock):

- The door, in its new form (gate N): the record's number is this build's (nothing to do), is in `OLDEST_SOURCE..SCHEMA_VERSION` (a source), or is refused as today.
- The marks: `s3-restoring`, `backup-unfinished` and `wal/DAMAGED` (D99) refuse, with their own words.
- The whole tail is read with `wal::read_files` and the decoder of each file's form (L1): a whole record that cannot be read stops the upgrade here (D25), and nothing was changed.
- Room (B15).
- Tantivy's checksum of the source files (`Index::validate_checksum`; it covers the files that are both managed and named by `meta.json`, not every file) and the table of each packed file (`packed.rs`). **Only in `run`, under the lock. `--check` does not read the files:** it runs with no lock next to a live writer, a merge can delete a file in the middle of the read, and a full read of a store is not a thing to do on a production machine without being asked.
- The report: the number, the kind of the steps, the bytes of the source, the room, the records of the tail, whether the store is apart, how many deletes by filter the tail holds.

**Prepare.** `create_dir` of `gen-N+1` (an error if it is there: the leftover rule ran before); flush the store folder. No mark file: the record is the mark. A generation folder that the record does not name is not live, for every build.

**Build.** B6.

**Verify** (a rebuild). While it read the source, the build made a count and a sum of a 128-bit hash of each span as its export line (`Export::line`), and the same for each score. It walks every live stored document of the new generation with the same code and makes the same sums: equal, or the upgrade fails. The count of summaries is the count of distinct trace ids. Tantivy's checksum of the new files. Then, as the backup does (`backup_keeping`): a read-only open of the new generation that counts spans and traces. A failure removes `gen-N+1` and leaves the source.

**Recover.** The carried tail must pass the recovery of the NEW build before the source goes: `Span::rules` and `Score::normalized` of the new build can refuse what the old one took (`agent-storage.md`, D322, "Not covered"). So the upgrade opens `gen-N+1` as a writer store before publish: the normal replay (`Wal::open` with the commit number of the generation), the normal commit, a close. **How it is opened:** the upgrade holds the writer lock of the store folder, and a second `WriterLock::acquire` in one process is refused (`store.rs`, `WriterLock::acquire`; test `a_closed_store_opens_again_while_a_child_has_copies_of_its_lock_files`). `Store::open(gen-N+1)` would also write a record and a lock file INTO the generation folder (U10). So there is ONE internal open, `Store::open_in(store folder, live folder, the held lock)`: the code of `open_how` with the lock given, the files in the live folder, and no look at the record (the generation is not published yet); it asks the rest of the door on the live folder (both payloads, the names in `wal/`). The build store of B6 is opened the same way. The same call serves `--upgrade auto` inside the S3 `prepare`, which holds the writer lock already (`writer.rs`, `prepare`). An error here fails the upgrade, and the store is the source. Replay stays in one place. After it the tail of the new generation is empty, but for records that a normal open leaves (a delete by filter that matched nothing).

**Publish, the whole order.** "Flush" is the flush to the drive of `IndexDir::atomic_write` (on macOS `F_FULLFSYNC`), not a plain `fsync`.

1. Flush every file that the upgrade wrote or copied itself: the copies of a relink where a link failed, both `meta.json` and `.managed.json` of a relink, the files of the tail. (The files of an index commit are flushed by the commit.)
2. Flush the folders from the inside out: `gen-N+1/traces/`, `gen-N+1/wal/`, `gen-N+1/`.
3. Flush the store folder: the name `gen-N+1` is on the drive.
4. Write the temporary record (`.store.json.tmp`, a name with a dot) and flush it.
5. Rename it over `store.json`.
6. Flush the store folder.
7. An error in 5 or 6: report it, remove nothing. Both generations are whole, and the next open takes the one that the record on the drive names.

A kill does not test this order; a test that notes the steps does (as `magpie_s3::testing::STEPS` and `backup::Steps`). A real power cut on APFS or Linux: **not tested by anyone**.

**A read-only store in another process** (of the old build, on the source) stays on the files it opened. The old files are not touched at publish (U3), so it goes on answering the state before the upgrade until `--finalize`. What its `refresh` does after `--finalize`: **not checked**; gate R tests it. **A read-only store of a build that knows generations** reads the record again at each refresh: `Follow::newest` (`store.rs`) compares only `wal_seq` today, and after an upgrade or an `--undo` another generation can have the same number. When the live generation is not the one it opened, its refresh fails with "the store moved to another generation: open it again". This gives the procedure for a long rebuild with reads kept: B8.

## B5. Where the source data comes from

- **The source is opened read-only by the new build, with the schema that the source's own `meta.json` holds** (B0.2 fact 13), through `Pinned` over `Packed` (`dir.rs`, `packed.rs`), with no `check_schema` and no tokenizer.
- **The walk is not "stored documents only"** (version 3 said so; the review showed it false). `Store::export` builds a query (`export.rs`, `self.build(&q.filter)`: for no filter, the term of `doc_type`); `Export::new` and `open_segment` read the column `started_at` (the order of the walk); `Export::new` and `owners::Recipes::open` read the piece columns with `u64()`. So the source reader needs, of every source format: the terms of `doc_type` (or a walk over the live documents with a look at the stored `doc_type`), the column `started_at`, and the piece columns `p_in`, `p_out`, `r_in`, `r_out`. **The rule that a format change must keep: these stay readable in a source, or the source reader of that format reads them another way (`column_opt`, a stored value).** In a rebuild to the same format they are there by definition.
- **Every span is read with the read path of `Export`** (`export.rs`, `Export::next_row`, `Export::line`): `Fields::from_doc` for the stored values and the resolver of owners (`owners::Texts`) for `input` and `output`. With pieces a text can be a pointer to pieces of another document (B0.1): `get_first` on a text field is never the text. The three costs are read as the export reads them (`span::dollars`), to the nano-dollar.
- **The rule that a format change must keep:** the new build reads the stored documents of every source format from `OLDEST_SOURCE` on. `Fields::new` (`span.rs`) takes its fields by name from the schema it is given. A change that removes or renames a STORED field keeps a reader for the old name in `upgrade/source.rs`. A change of Tantivy's index format that 0.27's successor no longer reads needs the old Tantivy as a second dependency, or an in-between release: on the list.
- **Every field of a score** is in its stored document (`score.rs`: 12 fields); its key is made again.
- **Dead documents are not carried.**
- **Made again by the writer of the new build:** summaries, saved sums, session rows, trace numbers, the pieces and their numbers (`next_piece`), the cut of each text. `text_bytes` and `spans` of the payload start new: they size merges, they are not data.
- **A source that is apart:** the three rules of `Writer::repair`, applied while reading. A plain commit: the spans are those of the span index; the scores of `score_keys` go and `old_scores` come back (`Undo`). A drop (`drop_before`): the spans from the cutoff on are kept. A delete (`delete`): the spans whose trace has a live summary are kept. The new generation gets the commit number that `repair` would leave, and the tail is applied from there. **This is a second copy of rules that `repair` has.** The test that holds the two together: for a source that is apart, the rebuild equals "open with the source build, then export" (gate N, on fixtures made by the build of the tag).
- **Not in a store:** the text before masking; replaced versions; the spool; the mask counts.

## B6. Rebuild and relink

**Rebuild.** (The word here is the rebuild of a whole store by an upgrade, in `upgrade.rs` and `tests/upgrade.rs`. It is not the rebuild of an hour of pieces, `Writer::rebuild` and `tests/rebuild.rs`.) One internal call, `Store::replay` (`pub(crate)`, only the upgrade calls it): a store on `gen-N+1` with `Durability::None`, no mask, no prices, no retention, no commit timer, one indexing thread (D4, D53: the spans of a trace stay together). It takes spans and scores as `Store::add` and `Store::write_scores` do, but without the depth rule, `normalize`, `settle_cost` and the mask, with `replace: false`. **It does not ask `Span::rules` either** (`Fields::to_doc` asks them today, `span.rs`): a span of the source was accepted by the build that wrote it, and it is carried as it is, also when the rules of the new build would refuse it (`rules_change`, B2). The store is opened with `Store::open_in` (B4). The walk gives the spans in the order of `Export` (by start), in batches. The store commits by size as every store does. **EVERY commit of the build store holds the commit number of the source** (`wal_seq`), not only the last: a build that dies between two commits is thrown away anyway, and one rule is simpler than "the last". The number is given at the open (`Wal::used_up_to` moves the next number; a store with `Durability::None` appends no record, `Wal::append(None)`). `Wal::open` makes an empty current file in `wal/` at every open (`new_file`): the build removes it at its close, so **no file is in `gen-N+1/wal/` before the tail is copied**. With the copy order (A2), the order of the walk does not decide a summary.

- **Pieces:** the new store has pieces when the SOURCE has them (`next_piece > 0` in its commit payload), whatever the options of the caller say: an upgrade must not change what a store is. The source's pieces are not carried: they are a way to store a text, and the text is what is carried.
- **Doc store settings** (`compression`, `docstore_block_bytes`) are those of the caller's options, as for every writer (D69).

**Relink**, only when all of C1 to C5 hold and a test on the fixture of the version before says so:

- C1. Every document means what it meant. C2. A query gives over an old document the answer it would give if the new build had written it (a new field for new input: yes; a field that the writer computes for every span: no). C3. No analyzer changes. C4. No summary, sum or session row of existing data changes.
- C5. In Tantivy's schema the change only adds fields at the end; no option of an old field changes; **a new field has no fieldnorms** (run, B0.3: with fieldnorms the first merge of an old and a new segment fails); **and a new number column is read with the optional call** (`column_opt`; run, B0.3: `u64()` is an error for a segment with no such column).
- Built as: hard links into `gen-N+1` to every file that the two `meta.json` name (`CommitPoint::files`; a copy where a link fails, flushed: B4); new `meta.json` made from Tantivy's `IndexMeta` with the schema of the build and the payload of the new number; `.managed.json`; the tail. A source that is apart stays apart, and the open of Recover repairs it. Hard links are safe because a named file never changes (B0.2 fact 8): the old generation and the new one share bytes, and a merge of the new one writes new files.
- Verify for a relink: the same sums as a rebuild (it reads every stored document), or only the counts: decided when a relink is built.

**Built (2026-12-29, `store/upgrade.rs` `relink` and `verify_links`).** The step from 14 to 15 is the first relink. Verify compares identity, not content: the segments of each index, and each named file as the same file or a copy with the same bytes. No checksum of the source runs. The test format (16) is still a rebuild. The text below is the design of before.

Losing the relink loses only the cheap way; a rebuild is a whole upgrade by itself. **The relink is NOT built in phase 2 (the review's point 10, accepted): the test format of gate N is a rebuild only. The relink stays here as an option for the first real format change that fits C1 to C5.** One more rule for that day: **never hard-link a file of the write log.** `Wal::open` truncates a file with the name of its next record (`new_file`) and appends to it: through a hard link that would change the source.

## B7. The tail, and a change of the log form

The tail of the source is the log files of its `wal/` that hold a record above the commit number of its span index (`wal::read_files`, each file with the decoder of its form, L1).

**When the step does not change what a query means** (`queries_change` false): the files are copied byte for byte into `gen-N+1/wal/` under their names (a copy, flushed: never a hard link). The open of Recover applies them exactly as an open of the source would (B0.2 fact 6): the same numbers, a cut last record ends its file, a delete by filter runs again with the same rules on the same documents (D322, "Why a replay gives what the first run gave").

**When it does** (`queries_change` true), a delete by filter must not run (below). Then the upgrade writes the tail again, record by record, with `Wal::encode` and the numbers of the source:

| Record | What the upgrade does | Why |
|---|---|---|
| spans, scores | written again, with their numbers | applied by the open of Recover |
| a drop (`DropBefore`) | written again | its effect is a cutoff on a stored value: the same in every build |
| a delete of one trace (`DeleteTrace`) | written again | the writer takes it by the id, with no query of a caller |
| a delete by user id, session id or trace ids | **not run** (as a delete by filter) | `matching` (`store/delete.rs`) runs a term query for each: a step that changes the terms of these fields changes what they match. Version 3 said "the same in every build"; that is true only while `queries_change` is false |
| **a delete by filter** | **not run.** A record that does nothing takes its number (a delete of an empty list of trace ids), so that the numbers have no gap. The report counts it | below |
| the outcome of a delete (`DeleteOutcome`, D699) | written again, with its number | it changes nothing. Its delete is written as the record that does nothing, so an outcome "ran" finds no trace (`wal::rewrite_tail`) |

That a delete of an empty list of ids is applied as "nothing" by the replay (`Op::Delete`, `Writer::delete_traces`): **not checked**; it is the first test of this rule in gate N. If it is not so, the record that does nothing is an empty record of spans.

**A delete by filter in a tail is resolved as an effect, with the rules of the build that took it.** Its effect then was one of two things. (1) The call returned: then it matched nothing, because a delete that matched is in a commit before its call returns (L3, D253), and a delete that was refused at its turn is under a commit number too (D322). Its effect is nothing. (2) The call did not return (the process stopped inside it): then no effect was promised, and the caller has no answer. The upgrade cannot tell the two apart, and it does not have to: in both, running the filter with the rules of the new build can only delete traces that the old build did not promise to delete. In case 2 the delete is not done; the report says "N deletes by filter did not finish: run them again", without their text. The text of the filter is not copied into the new log.

The example of the review of version 1: a trace with `café`; the old tokenizer keeps it apart from `cafe`; a delete by the text `cafe` returns 0; a stop before the next commit; an upgrade to a tokenizer that folds accents. Running the record would delete the trace.

**Not chosen: run the filter with the old rules** (it needs the query code of each old version). **Not chosen: refuse the upgrade** (a delete that matched nothing, followed by a close, leaves its record for the next open: a normal path would then need the old build).

**A change of the log form with no change of the indexes.** The newer build reads the old files by their names, applies them, and writes its new files in the new form under a new ending. The number in the record and in the payloads rises before the first record in the new form is appended. A stop at any point leaves files that each say their form, and an older build is refused by the record. Not built until a form changes.

## B8. The command and the API

**Explicit by default (`D517`).** A build that finds a store of an older number does not change it at an open. The error says what the store is and names the one command. Why: an upgrade ends the way back for the binary (an older build refuses the store from publish on), a rebuild takes the store away from writes for its whole time, and it needs disk. A company decides when that happens. A person on a laptop sets one option once.

- `magpiedb::upgrade::check(path) -> Report`: Inspect only. No lock, no file made. It runs on a store that a server of the old build has open.
- `magpiedb::upgrade::run(path, &Options, &UpgradeOptions, progress) -> Report`: B4, states 1 to 6. `UpgradeOptions { keep_old: bool (default true), abort_at: test only }`.
- `magpiedb::upgrade::finalize(path)` and `magpiedb::upgrade::undo(path, lose_writes: bool)`: B10.
- `Options::upgrade`: `Never` (the default: an open of an older store is the error `Error::NeedsUpgrade { from, to, kind }`) or `Auto` (a WRITER open runs the upgrade first, with `keep_old: false`, then opens; **a read-only open never upgrades**: it gets `NeedsUpgrade`. An `Auto` open also finishes a removal of old files that a crash stopped: old files with no `meta.json` of the old span index).
- The server: `magpie-server upgrade --check | [--finalize | --undo [--lose-writes]] (--dir <store folder> | --tenants-dir <folder> [--tenant <id>])`, with the store options that decide what the new store is (`--pieces`, the doc store options, `--min-free-mb`). The answer is one JSON object, as `magpie-server backup` (`crates/server/src/backup.rs`); exit code 1 when a store failed. And the flag `--upgrade auto` of the server itself.
- **A server that finds a store that needs an upgrade** (no `--upgrade auto`): one local store: the start stops, with the command in the message (today's rule for a store that does not open, `local.rs`). Tenants: B14.
- Node and Python get `upgrade.check`, `upgrade.run`, `upgrade.finalize`, `upgrade.undo` and the option, in gate C.
- **The store takes no writes and no reads through the new build during the upgrade** (the owner's decision 3: writes are refused with 503; no write buffer). Time: F163 (15 s for 0.45 GB of files, 5 minutes for 21 GB, on 16 CPUs). The docs of gate C say what to do before a long rebuild: put an OpenTelemetry Collector in front, with `retry_on_failure.max_elapsed_time: 0` and a persistent queue (`sending_queue.storage`); by default the Collector gives a batch up after 300 s ([exporterhelper](https://github.com/open-telemetry/opentelemetry-collector/blob/v0.98.0/exporter/exporterhelper/README.md)). Reads can go on through the OLD build: start the old server with `--read-only` on the folder (a read-only open takes no lock, B0.2 fact 4), run `upgrade` of the new build, then stop the old server and start the new one. The old server answers the state before the upgrade for the whole time (U3). Gate C tests it with the published 0.1.0.
- A patch release never changes the number.

**Not chosen: an upgrade at every open by default.** It is what ClickHouse and Elasticsearch do, and their way back is "restore a backup" (B0.4). A new image started by mistake (a `helm upgrade`, a rolled-back deploy) would then make the store unreadable for the old image.
**Not chosen: three modes** (version 2.1: a relink by itself, a rebuild by command). A relink also ends the way back for the binary, so it needs the same decision.

## B9. S3

- **The upgrade is local, and it comes before every step in the bucket.** `magpie-server upgrade --dir` needs no S3 flag and makes no request. With `--upgrade auto` the server runs it right after the local door of `prepare`, before the probe, the note, a download or a claim.
- **The door on a manifest gets three answers** (today two): this build's number: go on; a number in `OLDEST_SOURCE..SCHEMA_VERSION`: "an older store that this build upgrades"; any other: refused. Who takes "older": the writer in `prepare` (a claim on an older manifest is right when the local store is the upgraded one and is not behind: `local_seq >= m.wal_seq`, the rule of today) and `restore`. **A reader never takes it** (`Reader::open` fails and says "upgrade the writer first"; `Reader::update` keeps its manifest): a reader has no upgrade. **With `Never` (the default) the writer does not take it for an EMPTY folder either:** an empty folder and an older manifest are refused at the manifest door, before the probe, the note, the download and the claim, with the command in the message. (Version 3 let the download run and refused after it.)
- **A local store that is newer than the bucket** (an upgrade, then a stop before the first upload) is the normal state after an upgrade: the build that made it goes on, and uploads. An older build is refused by the local door before it writes the note or a claim (D251, built).
- **The uploader reads the files of the live folder** (`door::live`). The names in a manifest stay names inside a generation. After a rebuild every file is new: the whole store is uploaded again under `seg/<writer id>/`, a new id at each start (`writer.rs`), so no object of the old generation is written over. After a relink the files have the names of the old generation, and `Uploader::upload` finds them in its list and uploads only the manifest: **not checked** against the writer id in the key (a new writer id may upload them again); gate S reads and tests it. The size of the first upload: **not measured**.
- **Publish in the bucket** is the conditional create of the next manifest: both `meta.json` of the new generation. `wal_seq` goes on (U6). The lease during a long local upgrade: the upgrade runs BEFORE the claim, so no lease is held while it runs; another writer that takes the bucket in that time makes this folder "behind" or "not the owner", and `prepare` refuses it as today. Gate S tests it.
- **Readers.** A reader of an older build refuses the new manifest at its door (`Manifest::check`, built), keeps the one it has, and answers until the cleanup removes the objects (`--s3-gc-grace`, 30 minutes by default, after the next manifest). After that its reads fail with an error that names the object (`reader.rs`), never with a wrong answer. So: set the grace longer than a restart of the readers; upgrade the writer; restart the readers with the new build inside the grace. **Readers of the old build answer during the whole local upgrade.**
- **The restore of an older manifest with a newer build** (an empty folder, a bucket that the old build wrote): the download makes a store of the manifest's number in the root layout, and its record gets THAT number (`internals::write_record` gets the number as an argument; today it writes this build's). Then the local upgrade runs by the policy. No second way.
- **Going back with a bucket** (B10): after a local `--undo` the folder is a store of the old number again, and the bucket holds manifests of the new number: the old build's `prepare` refuses the newest manifest at its door. The way back is a prefix with no store: the old build uploads the folder there. Deleting the new manifests in the bucket is not built: on the list.
- **Tenants with S3:** not built in the server (`--s3` is for one store).

**Built (gate S, 2026-12-13; F162, D629 to D632).** Where the code differs from the text above:
- **`prepare` never runs the upgrade.** It asks every question that needs no upgrade, changes nothing in the bucket and returns `NeedsUpgrade`; the caller (the server) upgrades the folder and calls `prepare` again. The design wanted the upgrade inside `prepare` with the writer lock held: then the server could not open its ports, say how far it is, or count the starts in one way for both kinds of store. The lock is free between the two calls, and that is safe: the second `prepare` asks every question again. So the test `auto_inside_prepare_uses_the_held_lock` does not exist.
- **The first claim has the content of the OLDER manifest.** "Publish in the bucket" is then the first upload. A kill between the two leaves the older store in the bucket, whole, and the older readers follow the claim.
- **An empty folder and `auto`:** the download is an older store, whose record has the older number, and the note has `download_of`: the writer whose manifest it is. After the upgrade the folder is taken only when the newest manifest is still by that writer and the folder holds its last write. Without that note a stop between the upgrade and the claim would leave a folder that belongs to nobody.
- **A hole that the design did not see:** an upload that is longer than the lease let another writer take the store (the lease was renewed only between two uploads; also in 0.1.0). The first upload after an upgrade is the whole store. The lease is renewed while files go up now.
- **The command on the folder of an S3 writer** is the right way and not refused (point 4 of the review): the upgrade is local, and the line says what the bucket still has and what comes next.
- **The uploader after a relink** (read and run, 2026-12-29): `Uploader::upload` takes a file as uploaded by its NAME, from the manifest that the writer claimed. A relink keeps the names, so the new manifests name the objects of the old writer and only new files go up (`upgrade_of_a_writer_and_its_readers`: 33 objects shared).

## B10. Going back (downgrade)

- **Until publish the source is not touched.** Stop the upgrade, start the old build: the store is as it was. A folder `gen-N+1` may be left: the old build does not touch it (B0.3), and the next writer of the new build removes it.
- **After publish, the old files are the go-back copy** (`keep_old`, the default of the command): the old generation, whole, with its own tail, as the source was. It costs disk: all of the old store for a rebuild; for a relink only what the new generation writes anew.
- **`finalize` and `undo` ask the door first** (the marks, the record, the payloads of the live folder), as every way into a store folder.
- **`upgrade --undo`** (the NEW build runs it; the old one cannot): under the writer lock, it checks that the old generation is whole (its `meta.json` is there: `--finalize` removes that file first), replaces the record with the record of the old generation (atomic, as publish), flushes, and removes the newer generation folder. **Every write after the publish is lost.** The command counts them (the commit number of the new generation and its tail against the number at publish, which the report of the upgrade wrote into `gen-N+1/upgrade.json`) and refuses when there is one, unless `--lose-writes`. With no later write nothing is lost.
- **`upgrade --finalize`** removes the go-back copy: first the `meta.json` of the old span index (flushed: from here an undo refuses), then every other old file. After it the store has one generation. A crash in the middle leaves files that the next `--finalize` removes.
- **One go-back copy at most.** An upgrade refuses to start while a go-back copy of an earlier upgrade is there: finalize first. So a store never holds three generations.
- **With `--upgrade auto`** there is no go-back copy: the old files go right after publish. The way back is a copy the user made before (stop the old server and copy the folder; a later release: `magpie-server backup` of the old build).
- **Why the backup of ANU-114 is not the go-back copy.** (1) Release 0.1.0 has no backup command (`git cat-file -e v0.1.0:crates/core/src/backup.rs` fails: the file came after the tag). (2) The new build cannot back up a store of an older number: `backup_keeping` asks the door first. (3) A backup is the last commit only; it refuses a store with a tail and no writer (D431), and a store that is apart. The go-back copy must be the source with its tail. The kept old generation is that, at no copy cost.
- **Privacy.** A kept old generation holds text of users deleted since the upgrade, and spans that retention dropped since. `purge_deleted` on a store with a go-back copy removes the copy first (it is a finalize) and says so in its report: a purge promises that the text is gone. A delete or a drop alone does not remove it. `Store::health` gets the copy (its bytes, since when), and the server writes one log line a day while it is there. The docs say: finalize before your retention period ends.
- **Not promised:** an older build never reads a newer generation; there is no conversion down (etcd converts down one minor version; we go back to a copy).
- A patch release never changes the number.

## B11. Privacy and masking

`Store::replay` is a third way into the index (D77 names two). It is allowed because it takes spans and scores out of a store, where their text is masked. It is `pub(crate)`, and only the upgrade calls it. **The tail is not "masked text" in every record:** a delete holds what the caller gave (A6). The byte copy of a tail copies such a record as it is, into a log of the same store, where it stays until the commit of Recover; the written-again tail copies no delete by filter (B7). An upgrade makes one new place with text: the new generation folder. **The words of D77 change in the same change that adds `Store::replay`**: "masking runs in ONE place: `Store::add` and `Store::write_scores`; never add a write path that does not go through these two" gets its third path, named, in every copy of the rule (the root `AGENTS.md`, `crates/core/docs/agent-storage.md` "Masking", the docs of `mask.rs`). A build that fails removes it; a file that cannot be removed is an error that names it (D106).

## B12. The gates, in build order

After each gate every test is green: the core suite, `cargo test -p magpie-server`, the model test, `magpie-stress crash`. Timed runs: a quiet machine, AC power, back to back (Rule 2). Planted bugs go to `results/planted-bugs-anu118.jsonl` (`results/anu118/plant.py`, in a scratch worktree with its own target folder). Each bug must fail a test of its rule, on a copy where the unchanged tests pass (lessons, D361).

### Gate L. The two layouts (no upgrade yet)

- **Build:** the field `generation` in `door::Record` (optional; absent is the root layout); `door::live`; every path of B3 through it; the leftover rule; `magpiedb::backup` of a store in the generation layout (the copy is in the root layout, with no field); the S3 hook and `local_seq`. `SCHEMA_VERSION` stays 14. No user can make a generation yet: only the test switch does.
- **The test switch:** `testing::GEN_LAYOUT` (per thread; `MAGPIE_TESTING_GEN_LAYOUT=1` for a whole process, only with a test feature `test-gen-layout`, by the rules of D340): every NEW store of the thread is made as generation 2 (the record with the field, the files in `gen-0000000002/`). **And the store folder gets a DECOY: a whole small store of other content in the root layout** (its own `meta.json`, `traces/`, a log file with a record, a segment file that no commit names), as the go-back copy of a real upgraded store. A path that still reads the store folder then gives a wrong answer or changes the decoy, and a test sees it (the review's point 2: with an empty root such a path passes with no word). `the_decoy_is_untouched`: every file of the decoy is hashed at the first open and compared at the close of each test store.
- **Tests:** the WHOLE core suite, the server suite, the model test and `magpie-stress crash` run once more with the switch on: every answer the same. `a_store_in_a_generation_answers_as_in_the_root` (a root store moved by hand into `gen-0000000002/`, both layouts side by side). `a_refused_open_changes_nothing` (`tests/compat.rs`) with a generation above the live one, a record with a generation whose folder is missing, a `generation` of 0 or 1 with the field. `leftovers_above_the_live_generation_go_and_the_old_copy_stays`. `a_leftover_that_cannot_be_removed_stops_the_open`. `a_backup_of_a_generation_is_a_root_store`. The S3 list with MinIO (`MINIO_BIN`, `S3_TESTS=require`) with the switch on. The probe of B0.3 as a test: `a_build_of_14_and_a_folder_of_a_later_layout`.
- **Planted bugs:** `door::look` reads the payloads of the store folder for a generation store; `Wal::open` gets the store folder; `empty_spool` gets the store folder; the leftover rule removes the generation BELOW the live one; the leftover rule runs before the door; the backup copies from the store folder; `disk_bytes` reads the store folder; the uploader opens files in the store folder; a record with the field and no such folder becomes a new store; `open_room` reads the store folder (`log_and_unfinished`); `has_store` reads the store folder; `local_seq` reads the store folder; `Store::open(<store>/gen-N)` opens.
- **Measured:** the time of one open, and of 1,000 small stores opened in a row, against `main`, back to back.
- **Stop rule:** one test of today's suite that fails in the generation layout for a reason that is not a path through `door::live` (the layout then needs more than a path, and the staging design of B3 "Not chosen" is weighed again). A measured cost of an open in the root layout.

### Gate R. The rebuild to the same format

In the normal build, format 14 to format 14: `upgrade::rebuild_same(path)` (a test and tool call, `#[doc(hidden)]`). It is the whole machine of B4 with the source reader of this build.

- **Build:** `upgrade.rs` (states 1 to 6, `Steps` with `testing::UPGRADE_ABORT_AT` and `testing::UPGRADE_STEPS`), `Store::replay`, the commit that sets its number, the source walk with the three rules of a store that is apart (B5), the sums of Verify, the byte copy of the tail, Recover, publish with its flush order, `upgrade.json`, `finalize`, `undo`, the room check (B15), the report.
- **Tests:**
  - `a_rebuild_gives_the_same_store`: every answer of `tests/fixtures.rs` `answers` (spans, scores, traces with `preview_chars` 200 and 201) before and after, for `v14-clean` and `v14-damaged`.
  - The model test: a new operation, "rebuild", at least 12 times in a run (the rule of `model_big_traces`), also with copies of different content, with pieces on, with big traces, and with a small cache. After it every check of the model holds (`model_json` included).
  - `a_kill_at_every_step_leaves_a_store_that_opens`: a child process aborts after each step (`UPGRADE_ABORT_AT` 1 to the last, as `tests/backup.rs`). After each: the store opens with every accepted write; the next rebuild finishes; the answers are the same. The steps inside publish (after the temporary record, after the rename, before the last flush) are steps of their own.
  - `publish_flushes_in_order` (the noted steps, and an error injected at each).
  - `the_source_is_untouched_until_finalize`: every old file is hashed before the upgrade, after publish, and after 100 writes, a delete and a merge in the new generation: the hashes are equal.
  - `rebuild_of_a_store_apart_equals_its_open`, three cases (a plain commit, a drop, a delete; `testing::ABORT_BETWEEN_COMMITS`): the rebuild of the apart store against the export of a copy of it that was opened normally.
  - `the_tail_is_applied_as_an_open_applies_it`: a tail with spans, scores, a drop, deletes by ids, a delete by filter that matched nothing, a cut last record.
  - `the_tail_passes_the_recovery_before_publish` (a record that the replay refuses, made with `testing::FAIL_APPLY`: the store is the source after it).
  - `a_rebuild_masks_nothing_and_prices_nothing` (a mask policy and a price table in the options of the upgrade change no byte of a span).
  - `a_store_with_pieces_is_rebuilt_whole` (texts with pointers, `tests/pointers.rs` shapes; into a store with pieces on and off).
  - `a_generation_folder_is_not_a_store`: `Store::open(<store>/gen-N+1)`, writer and read-only, is refused during the build (from the hook of a step), after a kill before publish, and after publish; no `store.json` and no lock file is ever in a generation folder.
  - `a_reader_fails_loudly_when_the_generation_changes` (a read-only store of this build over an upgrade and over an `--undo`).
  - `undo_puts_the_source_back`, `undo_refuses_after_a_write_without_the_flag`, `undo_refuses_after_finalize`, `finalize_removes_only_the_old_generation`, `a_kill_in_finalize_and_in_undo` (each step).
  - `a_purge_removes_the_go_back_copy_and_says_so`.
  - `no_room_refuses_before_a_byte` and, on an APFS disk image (`Disk` of `tests/disk_space.rs`), `a_disk_that_fills_in_the_build_leaves_the_source`.
  - `a_reader_of_the_source_answers_until_finalize` (a read-only store in a child process, held over publish; what its refresh does after finalize is written down).
  - `magpie-stress upgrade-crash`: the crash test with a rebuild in every group, killed at a random time.
- **Planted bugs:** the walk reads a text with `get_first` (a pointer is lost); the walk carries dead documents; the costs go through a float; the build runs the mask; the build runs `normalize`; `replace: true`; the last commit has number 0; the tail is copied before the commit number is set (records applied twice); a cut last record is copied with one byte less; the sums compare counts only; Verify adds the hashes with XOR (two equal copies cancel); Verify reads the source two times; a commit of the build store has another number than the source's; an empty log file stays in `gen-N+1/wal/`; the build opens `gen-N+1` with `Store::open` (a record and a lock file in the generation folder); Recover is skipped; the record is renamed before the generation folder is flushed; the temporary record is not flushed; publish removes the old `meta.json`; the leftover rule removes the go-back copy; `undo` does not look for a later write; `undo` removes the old generation; `finalize` removes the live generation; a store apart by a drop keeps the spans before the cutoff; a store apart by a plain commit keeps the new scores; a failed build leaves `gen-N+1`; the room check counts the free space of another volume.
- **Measured:** nothing timed here. The counts of the report (spans, scores, bytes, steps).
- **Stop rule:** one accepted write that an open of the source would give and the rebuilt store does not. A state of B4 after which a store opens neither as the source nor as the new generation. A rule of `repair` that the reader cannot give without a write to the source.

### Gate N. The next format (test only, a rebuild), the door of a newer build

- **Build:** the test feature `test-next-format` (D340: its mark, its `compile_error!`, its names in `.github/release-check.sh` and `.github/package-check.sh`): `SCHEMA_VERSION` is 15 and the schema has one more field, a number column with no terms and no fieldnorms (`x_next`), which the writer sets for a span that carries a test attribute. The step 14 to 15 is in `upgrade::STEPS` as a REBUILD (no relink is built: B6); `testing::QUERIES_CHANGE` and `testing::RULES_CHANGE` set the flags. The door: `OLDEST_SOURCE`, the three answers, `Error::NeedsUpgrade`, the new words of `version_error` for an older number. The source reader for format 14. The written-again tail (B7).
- **More fixtures of format 14** (a decision, `D524`): `v14-apart-drop`, `v14-apart-delete`, `v14-nolog` (`Durability::None`, a spool file), `v14-pieces`, `v14-tail-filter` (a delete by filter that matches, in the tail: a process stopped inside the call). Made with the maker of gate N at the code of the tag `v0.1.0` (a worktree at the tag with the new maker file), so the build that wrote them is the build that users have. Their expected files are what that build gives after a normal open.
- **Tests (the feature build, its own target folder):**
  - `a_later_build_keeps_the_release_fixtures`, as it is, with `Options::upgrade: Auto`: every fixture ends as an open store with the expected spans, scores and traces. And with `Never`: `Error::NeedsUpgrade`, no byte changed.
  - Each fixture by a rebuild: the same answers; every span with the test attribute has `x_next`.
  - `an_old_span_that_the_new_rules_refuse_is_carried_as_it_is` (`RULES_CHANGE`).
  - `a_delete_by_ids_in_a_tail_is_not_run_when_queries_change` (user id, session id, trace ids).
  - `a_delete_by_filter_in_a_tail_is_not_run_when_queries_change` (`v14-tail-filter` with `QUERIES_CHANGE`: the trace is there, the report counts 1, the new log has no text of the filter) and `..._is_run_when_they_do_not`.
  - `the_record_that_does_nothing_is_applied_as_nothing` (B7, "not checked").
  - `every_open_refuses_the_newer_fixture_and_changes_no_byte`, as it is.
  - **With the published 0.1.0 binary** (`scripts/upgrade-from-release.sh`: it gets `magpie-server` 0.1.0 from the release, checks its hash, and is not part of `cargo test`): 0.1.0 makes a store through OTLP and `import`; it is stopped clean, and killed; the feature build upgrades it with a kill after each step; **after each step 0.1.0 is started on the folder**: before publish it opens the store with every write, after publish it refuses and no byte changes (every file hashed).
  - `magpie-stress upgrade-crash --old-bin <stress of the normal build>`: the old binary writes and is killed, the new one upgrades and is killed, the new one checks against the reference (the operations come from a seed, so both binaries know them).
- **Planted bugs:** the door takes a number below `OLDEST_SOURCE`; the door takes an older store with `Never`; a reader of S3 takes an older manifest; the source is opened with the schema of the build; `check_schema` is asked on the source; the build asks `Span::rules`; a delete by user id is carried with `QUERIES_CHANGE`; a delete by filter is carried with `QUERIES_CHANGE`; the record that does nothing is left out (a gap); the text of the filter is in the new log.
- **Stop rule:** 0.1.0 changes one byte of a published generation, or opens it. A fixture whose answers after the upgrade are not its expected files. A source format whose walk needs a column that the new build cannot read (B5).
- **Built (2026-12-12, branch `t3/anu118-nc`, F143, D555 to D559).** Where the code is not as this section says, the code is right; the differences:
  - The flags of a step are fields of its row in `upgrade::STEPS`, and `testing::QUERIES_CHANGE` / `testing::RULES_CHANGE` set them for one thread of a test.
  - The five more fixtures are made by `crates/core/tests/more_maker/` (`tests/fixtures_more.rs`), in a worktree at the tag `v0.1.0`. Their tests are in `tests/fixtures_more.rs`, not in `a_later_build_keeps_the_release_fixtures`.
  - `Options::upgrade: Auto` keeps no old copy (D557).
  - The new field of the test format is the FIRST of the schema, not the last, so every field has another number than in format 14 (after the review; F143).
  - A store with two numbers (the record and a commit payload) is never a source (D559): not in the design.
  - The model test of two builds is `model_two_builds` (`MAGPIE_MODEL_KEEP` in the older build, `MAGPIE_MODEL_OLD` in the newer one): not in the design, asked by the task.
  - Not planted: "a reader of S3 takes an older manifest" (gate S).
  - Not built here: a relink (B6). `an_old_read_only_server_answers_during_the_upgrade` cannot be built: see gate C.

### Gate C. The command, the server, the packages, the docs

- **Build:** `magpie-server upgrade` (B8), `--upgrade auto`, the tenants (B14), the fixed texts of `local.rs` and `tenants.rs`, `Store::health` with the go-back copy, the log line, `MAGPIE_UPGRADE_ABORT_AT_STEP`, Node and Python, `openapi.json` if a route changes, `docs-site/operations/durability-upgrades.mdx` and `limits.mdx` (the line "No upgrade in place"), the READMEs, `docs/agents/commands.md`.
- **Tests:** `crates/server/tests/upgrade.rs` with the real binary: `--check` on a store that a server has open changes nothing and holds no lock; the upgrade of a store that a server has open is refused at the lock; a kill at each step (the variable); a server with no `--upgrade auto` on an older store stops and names the command; with it, it upgrades and serves; `--undo`, `--finalize`; tenants (B14); a full disk. `an_old_read_only_server_answers_during_the_upgrade` (0.1.0, the script of gate N). Every command of the new doc page is run and its answer checked.
- **Planted bugs:** `--check` takes the writer lock; `--check` makes a file; a failed tenant ends the run; exit code 0 after a failed tenant; `--undo` without the count; the server upgrades without the flag; the message of a refused start has no command.
- **Stop rule:** a command of the docs that does not do what the page says.
- **MUST for gate C, from the review of gate R (commit `b2a45215`, 2026-12-12). Both are true in the code of gate R; neither is fixed there, because no user can make a generation before the command exists.**
  1. **A read-only store never sees the new generation by itself.** A read-only `Store` (and `magpie-server --read-only`) looks for a new commit by the change of `meta.json` in the folder that it opened (`store.rs`, the check before a query; `same_generation` runs only inside `reload`). After an upgrade that file never changes again, so the store answers the state before the upgrade for ever, with no error, also after a finalize (it holds its files open). Only an explicit `Store::refresh()` fails with "the store moved to another generation: open it again" (`a_reader_fails_loudly_when_the_generation_changes`). Gate C must make the automatic check see it: look at `store.json` too (its generation) at the same moment as `meta.json`, or on a timer, and then either fail loudly or open the new generation again. A test with `magpie-server --read-only` held over an upgrade: after the publish its next query fails loudly or answers the new generation, never the old state.
  2. **A `gen-N+1` folder of a killed rebuild stays until the next writer open of a build that knows generations.** It holds a full copy of the text of the store. A build of 0.1.0 that opens the store (the record still names the old files, so it opens) does not know the folder: a purge by 0.1.0 then says that the text is gone while the folder still has it, and the disk use is double. Gate C must: run the leftover rule in the command itself, also when the command stops with an error and at its next start (`upgrade`, `--check` reports it, `--undo`, `--finalize`); print the folder when it cannot remove it; and say in `docs-site/operations/durability-upgrades.mdx` that after a killed upgrade the operator runs the command again (or opens the store with the new build) before going back to an older build, with the name of the folder to delete by hand in that case.
- **The log sink (ANU-122) and the upgrade (built at the rebase of gate R onto `e7cb0e2e`).** The build store gets no sink (it has no write log; main refuses a sink with `Durability::None`). The open that applies the tail (`recover`) gets the sink of the caller: it gives the sink every record of the copied log files that it lacks, as every open does, so the copy after an upgrade is the copy after a normal open, byte for byte. A rebuild WITHOUT the sink in its options is an open without the sink: the new generation deletes the log files that the source kept only for the sink, and the next open with the sink is refused ("the write log no longer has record ..."); until a finalize an `undo` gets them back. Gate C: `Options::upgrade: Auto` runs inside an open, so it has the sink of that open; the server has no sink. The command of a Rust application with a sink must pass it (docs/guide/log-sink.md says so). After an `undo` that loses writes, the copy is ahead of the store, and the open with the sink is refused and names the restore from the copy.
- **MUST for gate C, from the re-check of the rebase fixes (commit `98ee1f43`, 2026-12-12), all about the log sink:**
  1. **After `undo(lose_writes = true)` the copy of the sink can mix two timelines.** The open compares the record NUMBERS of the copy and of the log, not their bytes (`wal.rs`, the check of `SinkHolds` in `Wal::open`). The steps: a rebuild with the sink; L new records (the sink keeps them); an undo that loses them; an open WITHOUT the sink (the operator goes around the loud refusal "the copy is ahead"); exactly L new records and a close; then an open with the sink: it is accepted, and the copy holds the lost records under the numbers of the new ones. Gate C must close it: an undo that loses writes leaves a mark that the next open with a sink reads (and refuses until a new copy starts), or the check of the open compares the bytes of the last record that the sink kept with the record of that number in the log.
  2. **A bad state of the sink is found only at `recover`, after the whole build.** A copy that is ahead, a copy with a gap, and `Durability::None` with a sink are refused by the open of the new generation (`upgrade.rs`, the step `recover`), so the upgrade fails after it wrote the whole new generation. Gate C must ask in `inspect`: the answer of `start()` against the log of the source and the durability of the options, before a byte is written.
  3. **Two ways out after an undo that loses writes, and the guide must name both.** `docs/guide/log-sink.md` named only the restore from the copy, which brings the lost writes back. The other way is a new backup and a new, empty copy (the lost writes stay lost). With a real format change (gate N and later) the first way is WRONG: the records after the upgrade are records of the new format, and they must never go into the old store. Gate C: the refusal of the open and the guide say which way holds, and a restore from a copy refuses records of another format.
- **Decided (Anurag, 2026-12-12): a rebuild without the sink stays an open without the sink.** Gate C passes the sink through the open.
- **Decided (Anurag, 2026-12-12): one old copy at most.** A second upgrade is refused until the first is finalized or undone.
- **Built (2026-12-12, branch `t3/anu118-nc`, F144, D560 to D566).** Where the code is not as this section says, the code is right; the differences:
  - Every answer of the command starts with one plain line on stderr (what happened, what to do now, the command to copy); stdout is one JSON object (D560).
  - `Store::health` is not changed: `Store::old_copy()` and one log line a day in the server (D566). No metric.
  - `openapi.json` is not changed: no route changed. The three answers of a tenant are 503 with a fixed text.
  - Must 1 of the review of gate R: built as "fail loudly" in every read call of a read-only store (D563). **`magpie-server --read-only` needs `--s3`, in 0.1.0 too: no server reads a local store while another process upgrades it.** So the test with `magpie-server --read-only` and `an_old_read_only_server_answers_during_the_upgrade` do not exist; the tests are on the library (`tests/upgrade.rs`).
  - Must 2: D564. The three musts of the log sink: D565 (the mark `.magpie-undo.json`).
  - "A full disk" through the command: the room check with a large `--min-free-mb` (refused, no byte changed). A disk that fills inside the build is tested in the core only (`tests/disk_space.rs`).
  - `UpgradeReport.spans` and `.scores` count what the build wrote from the old files, before the records of the write log are applied; the first line of the command says so.
  - The script with the published 0.1.0 binary: `scripts/upgrade-from-release.sh` (not part of `cargo test`).

### Gate S. S3

- **Build:** B9.
- **Tests** (`crates/server/tests/s3.rs`, MinIO required): a writer of the old format uploads; the local upgrade; the first start of the new writer uploads a manifest of the new number and the objects it needs; `a_reader_keeps_its_manifest_and_says_why` of gate D, run across a real upgrade (the reader is the normal build, the writer the feature build); a new reader on an old manifest refuses at its start; `a_restore_of_an_older_manifest_writes_its_number_and_upgrades`; `an_older_build_is_refused_after_a_local_upgrade_with_no_upload`; a kill of the new writer between the upgrade and the first upload; another writer takes the bucket during the local upgrade (the folder is refused, nothing is uploaded); the fault proxy (`magpie-s3-fault`) on the first manifest after the upgrade (a lost answer).
- **More tests (version 3.1):** `an_empty_folder_and_an_older_manifest_are_refused_before_the_probe` (with `Never`: no probe object, no note, no file, no manifest); `auto_inside_prepare_uses_the_held_lock`.
- **Planted bugs:** the download of an older manifest runs with `Never`; the upgrade runs after the claim; the uploader reads the store folder; a reader takes an older manifest; the restore writes this build's number; the manifest of the new generation has `wal_seq` 0.
- **Measured:** the objects and bytes of the first upload after a rebuild and after a relink.
- **Stop rule:** one object of the bucket that a refused start changed. A reader that shows a mixed state.

### Gate M. The measurements, and the long crash run

- **Built (2026-12-13): F163 has the numbers, F161 the crash run (500 kills of two builds, 0 accepted writes lost).** The rebuild writes as a bulk load now, and its walk runs on several threads (D622).

- B13, on a quiet machine, by the main session. A new F section in `docs/FINDINGS.md`. `magpie-stress upgrade-crash` for 500 kills.
- **Stop rule:** peak memory of a rebuild above the writer's own of a normal load of the same data (the upgrade must not need a bigger machine than the store; as written it does not hold, what it is for does: D634, F163). Peak disk above the room check of B15 (the check is then wrong: fix the factor first).

## B13. What must be measured before a promise

**Measured (gate M, F163):** the time, the peak memory and the peak disk of a rebuild on four data sets, the window with no writes, undo and finalize. **Still open:** a relink (not built), a store with pieces, 1,000 small stores, what a real OpenTelemetry sender does in the window, a real S3.

On the 10 M span store of the scale harness, and one store with pieces: a rebuild (the time of each state, spans per second, peak memory by `phys_footprint` and by a counting allocator, peak disk against the room check); a relink against the number of files; the walk of Verify alone; the first upload after a rebuild; the time a store takes no writes, and what an OpenTelemetry sender does in that time; how long a second build after a crash takes; the open of 1,000 small stores with the door of gate L. The only number today: 10 M spans were loaded at 96,373 to 111,075 spans per second (`docs/FINDINGS.md`, the line "Runs of the same binary differ here"): the write part of a rebuild alone is then 90 to 104 s by arithmetic. Not a result. A store of 1 B spans: not estimated.

## B14. Tenants

- **Each tenant is a store of its own, with its own record. A folder with tenants of two numbers is a normal state**, during an upgrade and after one that stopped.
- `magpie-server upgrade --tenants-dir <folder>`: every folder with a valid tenant id, one after another (never two at a time: one rebuild uses the disk and the memory of a writer). A tenant that fails does not stop the others: it is named in `failed`, the exit code is 1 (as the backup of tenants, D429). `--tenant <id>`: one. `--check` lists each tenant: its number, the kind, the bytes, the room, the tail.
- **Room is asked per tenant, right before its build**: the go-back copies of the tenants before it use the volume. `--check` says the sum for all tenants with `keep_old`, so that a person sees before the start that 300 tenants with go-back copies need the volume twice. `--finalize --tenants-dir` finalizes every tenant; the docs give the loop "upgrade, check, finalize" for a volume that has no room for all copies at once.
- **The server and a tenant that needs an upgrade** (`Tenants::get`): with no `--upgrade auto`, a request for that tenant answers 503 with a fixed text ("the store of this tenant needs an upgrade: run magpie-server upgrade"; no path, no number of another tenant), one log line per tenant, and the other tenants work. With `--upgrade auto`, **one upgrade at a time in the whole server** (a queue of one): the first request for the tenant starts the upgrade on a blocking task, or puts the tenant in the line; the tenant answers 503 with `Retry-After` until it is done; `--max-open-tenants` counts it as an open store. The hourly open for retention (`Tenants::open_all`) does the same: it passes over a tenant that needs an upgrade (no flag), or upgrades one tenant at a time (the flag).
- **A server of the OLD build on a folder where some tenants are upgraded:** it refuses those tenants at its door (503 with the error of the open, today's code) and serves the others. So the order for a company is: stop the old server, `upgrade --tenants-dir`, start the new server. Or with reads kept: the old server `--read-only`, the upgrade, then the switch.
- `Tenants::new` refuses a folder with the mark of a backup (D429). No new mark for an upgrade: a tenants folder has no state of its own.

## B15. Disk room, time and memory

- **The room check, before the first byte** (Inspect, and again right before Prepare). Need, on the volume of the store: for a rebuild, the bytes of the live files of the source (`CommitPoint::files`) times a factor, plus the bytes of the tail times `space::COMMIT_ROOM` (3: the commit of the replay), plus the reserve of the store (`Options::min_free_bytes`, `space::default_reserve`). For a relink: the two `meta.json`, the tail, the reserve. Under it: `DISK_FULL:` and the kind `StorageFull`, with the numbers, as the backup (`backup.rs`, `room`). A volume that gives no numbers is not looked at (`space::volume`).
- **The factor** covers the merges of the build (a merge writes its new segment before the old ones go, `space::MERGE_ROOM`) and a new store that is larger than the old one (pieces off where they were on; another doc store setting). The value is 2. Measured (F163): 1.0 to 1.47 times, so the check is on the safe side and stays (D623).
- **During the build** the new store keeps the reserve by itself: `Store::room` refuses a write with `DISK_FULL`, the upgrade fails, `gen-N+1` is removed, the store is the source. Merges ask `merge_room` as in every store.
- **With a go-back copy the store needs its size twice until `--finalize`.** The check and the report say it in bytes.
- **Time.** A rebuild is a bulk load of the store plus two walks of stored documents (the source, Verify). A relink is one hard link for each file and one walk if Verify reads. **Not measured** (B13).
- **Memory.** The writer of a load (`writer_heap_bytes`, the fact cache), the search pool is not used, one batch of spans from the walk at a time (bounded in bytes, as `max_queued_bytes`), the open files of the source. With pieces, the reader of a text with a pointer (`owners::Texts`) and the writer's tables (`plan.rs`) under their own budgets. **Not measured.**
- **Threads:** one writer store (`internals::store_threads`) and one read-only source. The server counts them for `--max-open-tenants` (B14).

## B16. How it is built before a real format change exists

- **Gate R needs no second format**: a rebuild from format 14 to format 14 runs every state of B4, in the normal build, under the model test and the crash test.
- **Gate N needs one**: the test feature `test-next-format` (format 15, one added column). It can be a relink or a rebuild by a switch, so one test format tests both kinds, the door of a newer build, and the older build's refusal.
- **The old side of a test is never the new build pretending.** It is the checked-in fixtures (made at the tag), the published 0.1.0 binary, and a `magpie-stress` built without the feature in its own target folder (lessons: one target folder for each feature set).
- **What the test format cannot show:** a change of the tokenizer, of a summary rule, of the packed layout, of Tantivy's format. And **a removed column or word list that the walk of the source reads** (`doc_type`, `started_at`, the piece columns, B5): the test format only adds a column. Each real change adds its row to `upgrade::STEPS`, its fixture of the release before it, and its own test "the rebuilt store answers as a store that the new build wrote from the same writes" (the model test with the operation "rebuild from the old build's store": two binaries, as `upgrade-crash`).

## B17. The review of version 3, and what version 3.1 does

An independent model read part B of version 3: "FIX first, then GO". It found no crash point that loses an accepted write. Each finding was read against the code of `a585f1a0`. **None could be shown wrong.**

| Finding | Checked in the code | Version 3.1 |
|---|---|---|
| 1. How is `gen-N+1` opened while the upgrade holds the writer lock? `Store::open` on it writes a record and a lock file into it | True. `WriterLock::acquire` refuses a second lock in one process (`try_lock`, `WouldBlock`); `open_how` writes the record of a folder that the door calls empty; the lock file is made in the folder that is opened. `prepare` of S3 holds the lock too (`internals::writer_lock`) | `Store::open_in` (B4, B6), U10, the test `a_generation_folder_is_not_a_store` |
| 2. The switch of gate L leaves the root empty; a real store has a whole old store there | True. `space::log_and_unfinished` reads `wal/` and `meta.json` of the folder it is given and takes a missing file as 0; `local_seq` reads `dir.join("meta.json")`; `has_store` and `is_empty` were not in the list of B3 | The decoy (gate L), four planted bugs, the list of B3 |
| 3. B5 is false: the walk runs a query, orders by a column, reads piece columns with `u64()` | True: `Store::export` calls `self.build`; `Export::new` reads `ff.u64(PIECE_COLUMNS[..])` and `ff.i64(STARTED_AT)`; `Recipes::open` reads four piece columns with `u64()` | B5 written again; B16 |
| 4. A rebuild runs the new `Span::rules` on old spans | True: `Fields::to_doc` starts with `s.rules()?` | `rules_change` in B2; `Store::replay` asks no rule (B6) |
| 5. Tenants with `Auto`: several upgrades at once | True by the design: each first request started one | One at a time (B14) |
| 6. U6 is false after `--undo`; `Follow` compares only `wal_seq` | True: `Follow::newest` | U6; the reader reads the record again (B4) |
| 7. `--check` and the checksum | True: `--check` holds no lock, and a merge deletes files | Only `run` reads the files (B4) |
| 8. S3: an empty folder, an older manifest and `Never` | True for version 3: it downloaded, then refused | Refused at the manifest door (B9) |
| 9. Nits: the number of every commit and the empty log file; never hard-link a log file; XOR; the limit of D142 next to U4; deletes by ids are term queries; `Auto` and a read-only open, and a removal that a crash stopped; `--pieces` follows the source; `finalize` and `undo` ask the door; the words of D77 | Each read: `Wal::open` makes its current file with `new_file` (truncate); `Wal::used_up_to`; `matching` in `store/delete.rs` runs `term(fs.user_id, ..)`, `term(fs.session_id, ..)` and a `TermSetQuery` of `tr_id` | B1, B2, B6, B7, B8, B10, B11, gate R |
| 10. Simpler: no relink in gate N | Accepted | B6, gate N |

**The owner's decisions (final, 2026-12-11).** (1) The command starts an upgrade; `Auto` never in a read-only open; with tenants one upgrade at a time. (2) The old files are kept until `--finalize` for the command, and deleted at once for `Auto`. (3) Writes are refused with 503 during a rebuild; gate M measures the window with no writes; the docs name the Collector settings (B8).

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
- Version 3: a third kind of step, each file written again with no document read (as 13 to 14 would have been): a rebuild covers it.
- Version 3: going back in a bucket by deleting the manifests of the new number; today the way back is a prefix with no store (B9).
- Version 3: a generation store made flat again (its files moved back into the store folder).
- Version 3: an upgrade on Windows, or on a file system with no hard links or no atomic rename (the relink then copies; the publish is not designed there).
- Version 3: a write buffer for the time of a rebuild (B8: writes are refused).
- A real power cut on APFS and on Linux for the order of B4 and B9.

## Decisions for PLAN.md when part A is built

1. The copy order (the fact part, the kept texts, the export line); on an equal key the summary takes the smaller copy; the long preview takes the copy whose text starts with the kept preview; no match is an error. No format change.
2. One compatibility number (`SCHEMA_VERSION`), in the record `store.json` and in both payloads; release 1 opens R and nothing else.
3. The door: before any change, on every way in, also in `prepare`, `restore` and the reader; a new store only in an empty folder.
4. The form of a log file is its name: 20 digits and an ending; a name of 20 digits with an ending that the build does not know stops the open; a later form keeps the digits and changes the ending.
5. A delete that changed something is committed before its call returns.
6. The three release fixtures and the test `a_later_build_keeps_the_release_fixtures`; an expected answer changes only by a decision.

## Decisions for PLAN.md of version 3 (ANU-118)

`D512` to `D525`, in `docs/PLAN.md`, section "ANU-118: the upgrade in place". All PROPOSED until the gate that gives them to users is built.

## Open questions of version 3

**For the owner (each: two options, and the pick of this design). ALL THREE ARE DECIDED (2026-12-11): the picks below, B17.**

1. **Who starts an upgrade?** (a) A command, and the server refuses to start on an older store until it ran; `--upgrade auto` for a laptop. (b) Every open upgrades by itself. Context: after an upgrade the old binary refuses the store, and a rebuild takes the store away from writes for its whole time. **Pick: (a)** (B8, `D517`).
2. **The go-back copy.** (a) The old files stay until `upgrade --finalize`: going back is one command, and the store needs its size twice until then. (b) The old files go right after the upgrade: no extra disk, and the way back is a copy the user made before. **Pick: (a) for the command, (b) for `--upgrade auto`** (B10, `D519`).
3. **Writes during a rebuild.** (a) Refused (503; OpenTelemetry senders send again), reads can go on through the old build in `--read-only`. (b) A buffer that takes writes and applies them after. Context: the time of a rebuild is not measured; gate M measures it. **Pick: (a), and decide (b) only with the number of gate M** (B8, `D525`).

**For the review.**

1. **Two layouts for ever** (B3): is `door::live` in every path less risk than a staging folder and one rename for each file under a mark?
2. **No mark file for an upgrade** (B4, Prepare): the record is the mark. Is there a state where a build of 14 or a newer build takes a generation folder that is not whole for the store?
3. **The rules of `repair` a second time, in the reader** (B5). Is the test "the rebuild equals open, then export, by the build of the tag" enough to hold the two together?
4. **The byte copy of the tail** (B7) relies on `Wal::open` applying the same files the same way in a folder with another commit history but the same commit number. Is there a state of `wal/` (sealed files, an empty current file) where that is not so?
5. **`purge_deleted` removes the go-back copy** (B10). Is it right that a delete alone does not?
6. **A reader of S3 never takes an older manifest** (B9): between the local upgrade and the first upload, new readers cannot start. Is that acceptable, with old readers still answering?
7. **Verify reads every stored document a second time** (B4). Is a count enough for a relink?

## What I did not check (version 3)

- **The published binary of 0.1.0 was not run.** The runs of B0.3 used the build of `a585f1a0` (format 14). That 0.1.0 refuses a record with a higher number or with `generation` is read in the source of the tag (B0.2 fact 2), not run on the binary.
- **Nothing of part B was run with Magpie's own folders:** a source opened with its own schema through `Pinned` and `Packed` with no `check_schema`; `Fields::new` on a schema of an older number (none exists with a record); a relinked store opened by `Store::open`; hard links through `IndexDir`. The probe of the added fields is plain Tantivy.
- **`Index::validate_checksum` through `Packed`** (the checksum is of the logical bytes): not run.
- **A delete of an empty list of ids as a record that does nothing** (B7): not read to the end, not run.
- **What `Follow` does in a read-only store of the old build after `--finalize`** (B4): run with the published 0.1.0 (F161, point 12): it keeps the data of before the upgrade and gives no error; after `--finalize` its `refresh` fails and its queries still answer the old data. The docs say to restart it.
- **The uploader after a relink** (B9): whether a new writer id uploads every linked file again: not read.
- **The cleanup (`gc`) of the S3 writer:** only its doc comment was read (gate S read it and tests it with an upgrade). **`crates/server/src/backup.rs`, `local.rs`, `tenants.rs`:** read in part (the opens, the failures). **The bindings (Node, Python):** not read.
- **The factor 2 of the room check, and every time and memory number:** measured in gate M (F163).
- **Linux:** every run was on this Mac (macOS, APFS). (Gates S and M ran on Linux; gate M on xfs.)
- **A power cut** for the order of publish: not made.

## Open questions for a review (version 2.1, part A)

1. **The walk of the long preview to the last segment** is the one cost of gate T in a store with no copies. If it can be measured, the stop rule ends the exact form of rule 1. Is "starts with" alone, with its limit (copies equal in 200 characters), acceptable then?
2. **Two writers of one order.** The writer compares facts and kept texts; a reader compares stored documents. One function serves both, and the model test holds them together. Is there a field of the fact part that the two paths do not give with the same value (`tags` is left out for that reason)?
3. **The number in two places** (the record, the payloads), with the rule "the record is never below a payload". Is there a path of release 1 where a payload could be above the record?
4. **The probe object** of `prepare` is written after the first manifest passed the door. On an empty prefix there is no manifest: the probe is then the first write, with only the local door before it. Right?
5. **L2** stops an open for a name of 20 digits and another ending. Can anything but a later build make such a name (an editor's copy, a backup tool)?
6. **A delete by filter in a tail is dropped at an upgrade** (B7). The proof stands on L3. Is there a path where a delete that matched returns before both commits?
7. **Three fixtures.** Is `apart` after a plain commit enough for release 1, or must a drop and a delete that are apart be release fixtures too?
8. **`export` keeps its order** (A2, rule 3): an export and an import of a store with copies of one start keeps one copy, which one is not promised. Is a line in the docs enough?
9. **Summaries in `expected-traces.jsonl`:** a later build that changes a summary rule on purpose must change an expected file by a decision. Is that the contract that is wanted?

## What I did not check (version 2.1)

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
