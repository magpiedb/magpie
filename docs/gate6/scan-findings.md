# F-g6-scan (number at the merge; F92 is the next free one on 2026-12-05): the streaming scan of pieces holds a byte budget, with the answers of the scan of today

Gate 6, step 4 (ANU-72). The code: `crates/core/src/scan_stream.rs`, `owner_stream.rs`, `store_stream.rs`; the tests: `crates/core/tests/gate6_scan.rs` and the unit test of `store_stream.rs`. The decisions: `docs/gate6/scan.md` (D-g6s-1 to 15). Measured on the branch `t3/bounded-streaming-piece-scan` at `f5abf6b`, after main `d76bd1f` was merged into it (gates 4 and 5, store number 14), on 2026-12-05; the commits of the branch after `f5abf6b` change documents and result files only, and one merges main `6a9febc` (`74a9e16`: no file of this step changed; the suites were run again on it, section 7; the other numbers were not measured again). NOT wired into a search: every number below is of the test hooks (`scan_stream::testing`), which put the streaming scan in the place of each scan of a query of `Store::build`.

Raw files: `results/gate6-scan/` (`peaks.json`, `real-stores.json`, `planted-bugs.jsonl`, `logs/`); `python3 results/gate6-scan/tables.py` prints the tables below from them.

**Limits of everything here.** One machine (this Mac), one run of each test, other jobs on the machine. No time is a result: no timed benchmark was run (the CPU seconds of the real stores are counts of work on a busy machine). Made-up text but for the three real stores. The bytes "in use" are counted by an allocator of the test file over the whole process: allocated bytes as the allocator is asked for them, no stack, no mapped file, no slack of the allocator, and not what the zstd library allocates for itself while Tantivy unpacks a whole block. The workspace of 64 MiB is the design's proposal, not a measured default.

## 1. The answers are the answers of the scan of today

The reference is the scan of `scan.rs`: whole texts in a small index, today's query on it. On main a text with a pointer is answered first by the count of the word limit and the fast prefix of gate 5 and by the fast search of gate 4, and by that scan only when they do not answer. So the test gives the fast search of the store no room (a reader budget of one byte) and takes the count of gate 5 away from the reference (`scan_stream::testing::reference`): the scan of whole texts answers for every text with a pointer. Same store, same searcher, same query of `Store::build`; the live documents are compared, and where Tantivy must ask each scan (one text part, or a scan alone) also what the two scans read: the count of texts, their bytes, and the sum of an FNV hash of each text.

| Test (`tests/gate6_scan.rs`) | What | Result (`logs/gate6-all.log`) |
|---|---|---|
| `the_words_of_a_text_in_parts` | The words of a text given in parts against the store's analyzer on the whole text: small texts of every rule of the tokenizer cut at every byte, long texts cut at random with windows of 8 bytes to 32 KiB | 72,564 cuts, 456,768 words: all the same |
| `the_matcher_is_todays_query` | The matcher against Tantivy's own `TermQuery`, `PhraseQuery`, `RegexQuery`, `RegexPhraseQuery` (the queries of `Store::build`) on a small index of one text | 4,419 queries the same (3,478 find their text: 475 `words`, 894 `phrase`, 1,234 `contains`, 875 `prefix`); 381 more are refused by the store before a query is made |
| `..on_stores_by_hand` | 40 stores laid out by hand: pieces cut at any byte, pointers to the span itself, texts of pointers only, values of 300 kB, end bytes with words | 5,476 runs of a query the same (4,417 with spans); the texts read compared in 4,811 runs; 192,536 texts and 330,961 pointer pieces read |
| `..on_written_stores` | 24 stores that the writer of pointers made (`Options::pieces`): histories sent again, several commits, upserts, a deleted trace | 3,298 runs the same (2,524 with spans); the texts read compared in 2,675; 74,712 texts read; 105 filters also against the query of the store as it is (gates 4 and 5 in front): the same |
| `a_lost_owner_is_an_error_of_both_scans` | A pointer to a piece that no span owns | Both scans: "the store is damaged ... has no live owner" |

The ways Tantivy asks a weight, each compared: a collector over the whole query (3,526 runs in the two model tests), `count` (3,539), and each scan alone by `scorer` walked (369), walked by seeks (341), `for_each` (323), `for_each_pruning` (330), `scorer_danger` (346). Every third run has a small workspace (three blocks of the store and 512 kB: 2,826 runs answered, none had no room), every second one keeps the matches of a segment as a list.

Two things that are NOT the same, by decision:
- **The texts read in an AND of two text parts** are not compared. Tantivy makes the scorers of an AND one after the other and stops at the first document that none can have (`boolean_weight.rs`, `create_aligned_scorers_for_intersection`); how far a scorer says it can skip depends on its kind, so the second part is asked for other segments. The first run of the tests showed it (64 texts read against 110, the same documents).
- **A refusal of one batch.** The scan of today refuses when the small index of ONE batch has more words for the pieces of a `contains` than the limit; the streaming scan has no such count (D-g6s-3). No generated store had the case (0 of 8,774 runs).

## 2. The bound: bytes in use at the peak of one count

`the_streaming_scan_holds_the_budget` (`results/gate6-scan/peaks.json`): stores laid out by hand, one count of a text condition on a read-only store, the peak of the bytes in use over the bytes in use before the call. The streaming scan with a workspace of 64 MiB (first count after the open, second count), the bytes its workspace had reserved at most, and the scan of today on the same store and query.

| Kind of text | Text with a pointer | Streaming: first count | second | reserved at most | Scan of today |
|---|---|---|---|---|---|
| few words, many times: 40 texts of 100 kB | 4.0 MB | 4,445,836 | 4,232,569 | 4,247,091 | 16,222,688 |
| many different words: 40 texts of 100 kB | 4.0 MB | 4,071,620 | 4,030,532 | 4,246,932 | 62,565,967 |
| Han: 40 texts of 100 kB | 4.0 MB | 4,278,125 | 4,156,729 | 4,263,166 | 19,115,044 |
| escape variants: 40 texts of 100 kB | 4.0 MB | 4,295,632 | 4,122,813 | 4,247,240 | 21,405,700 |
| one text of 6 MB (F67: 115 MB with the scan of today) | 6.0 MB | 6,142,016 | 6,056,592 | 6,276,773 | **115,448,732** |
| one text of 12 MB, every word another one | 12.0 MB | 12,192,340 | 12,056,592 | 12,276,773 | **219,538,847** |
| 31 texts of 1 MB, few different words (F69) | 31.0 MB | 8,856,340 | 8,467,881 | 8,268,559 | 25,306,929 |
| every candidate matches: 20,000 texts of 1.2 kB | 24.0 MB | 5,302,012 | 5,277,503 | 5,484,535 | 26,637,801 |
| a large map: 5,000 owners in one trace and hour, 20 texts of 200 pointers | 0.24 MB | 1,271,081 | 1,229,650 | 1,447,509 | 14,628,512 |
| pointers into 40 blocks of 1 MB: 20 texts of 40 pointers | 0.8 MB | 8,163,501 | 8,077,773 | 8,293,021 | 15,423,339 |
| a span of 30 MB in 600 own pieces, and a span that points to all of them | 30.0 MB | 30,181,255 | 30,052,263 | 30,286,083 | not run |

- Every kind is under the budget of 67,108,864 bytes, and no count had more than 4 MiB in use outside its workspace (the most: 587,781 bytes, the 31 texts of 1 MB). The scan of today is over the budget for the two kinds in bold; its numbers for the F67 kinds are F67's numbers again (16.0, 62.6, 115.4, 14.6 MB).
- **What the streaming scan holds is its largest block.** A text of 6 MB that is one value is a block of 6 MB of the document store, and the pool holds it whole while the workspace has room. The span of 30 MB with a workspace of 64 MiB: 30.3 MB.
- **With a workspace of 12 MiB the span of 30 MB is read as a stream**: 4,860,147 bytes in use at the peak, 5,156,923 reserved, one document read as a stream (the window of a zstd frame of level 9 is 4 MiB), the same count, and the scan read the 30,000,036 bytes of the text with the sum of the text that was written.
- **The pool keeps 8 MiB** (D-g6s-13): the 20 texts that point into 40 blocks of 1 MB reserved 8.3 MB, not 40.
- Each count read each text with a pointer once, whole: the count, the bytes and the sum of the texts are those the test wrote (asserted for every kind and workspace).

**Failing first.** The same bound on the scan of today fails (`the_scan_of_today_holds_the_budget`, ignored; `logs/failing-first.log`, exit code 101): "the scan of today has 115448732 bytes in use at the peak of one count, over the budget of 67108864; the streaming scan 6157565".

## 3. A reservation that is refused

`a_refused_reservation_is_a_slower_way_or_an_error`: a store with blocks of 4 kB, owners in several blocks and segments, a document of 60 kB. Three queries, each run once with room (287 to 292 reservations) and then once for each reservation with that one refused, whatever the room: 871 runs.

- 742 gave the documents of the reference: 655 after a block of the pool went for the room, 60 with the owners found by a walk of the columns (no room for the map), 27 with a document read as a stream (no room for its block).
- 129 gave the error that names the workspace ("the scan search has no room for ..").
- No run gave another answer, and after every run nothing was reserved.
- With workspaces from 16 kB up in steps of 24 kB: no answer below 286,720 bytes, the right answer from there on, never more reserved than the workspace has, and in use no more than reserved plus 4 MiB.

The block reader alone (`store_stream.rs`, unit test, `logs/unit.log`): every document of a store file of each packer (none, zstd 9, zstd 1) is in the block that Tantivy's reader takes it from, byte for byte, and every value is read as Tantivy's own reader of documents reads it; a block of 10,670,853 bytes read as a stream held at most 4,880,208 bytes at zstd 9 (packed: 4,570,624), 1,210,192 at zstd 1 and 65,536 with no compression; with no room for the window it is refused and holds nothing.

## 4. Scans at once

`scans_at_once_take_turns`: one scan holds a part of the workspace at a time (the workspace counts them: 1), also with four callers and with a query on four search threads; a scan that waits for the scan lock holds nothing of the workspace (0 bytes); the answers are the reference's. Four callers at once: 22,312,309 bytes in use at the peak, of which the workspace had 632,537 reserved; the rest is outside the scan (the queries of the callers: the patterns of `contains` and today's scorers; not split further). `a_scorer_keeps_its_matches_in_the_workspace`: in a segment of 6,000 documents a scorer holds 512 bytes for 100 matches (a list with room for 128) and 752 bytes for 200 (one bit for each document), to the byte, and nothing after it is dropped.

## 5. The real stores

`the_real_stores` (ignored; `results/gate6-scan/real-stores.json`, `logs/real-stores.log`): the three data sets loaded with `Options::pieces` by the bench loader of this build (store number 14, zstd 9, blocks of 1 MiB), opened read-only. Ten text conditions for each store: words of the words fields W at three ranks by document count, each as `words`, as `prefix` (its first letters) and as `contains` (its middle), and a phrase of three words of a span with a pointer. Each answered by the streaming scan (a workspace of 64 MiB), by the scan of `scan.rs` (the fast search given no room), and counted by the search of the store as it is (gates 4 and 5). Only the kind and the length of a query are in the files.

| Store | Spans, segments | Texts with a pointer read by one query | Queries with the same documents and the same texts read | Streaming scan: bytes in use at the peak (least, middle, most) | reserved at most | Scan of today: peak | CPU seconds of the queries: streaming, today |
|---|---|---|---|---|---|---|---|
| `small` | 809,982, 3 | 191,788 (322,252,252 bytes) | 10 of 10 | 8,728,446 / 9,569,508 / 29,672,173 | 8,907,973 | 40,044,725 to 41,210,794 | 48.8, 109.1 |
| `real-swe-smith` | 341,370, 4 | 97,745 (428,201,424 bytes) | 10 of 10 | 8,630,286 / 9,244,886 / 18,700,664 | 8,782,791 | 27,621,472 to 28,640,866 | 35.5, 75.4 |
| `real-lmcache` | 48,034, 11 | 27,638 (2,366,776,256 bytes) | 10 of 10 | 8,540,660 / 8,816,807 / 10,649,739 | 8,708,907 | 23,423,416 to 24,373,298 | 131.9, 244.6 |

- All 30 queries: the same documents as the scan of today, the same texts read (count, bytes, sum), and the count of the store's own search is the same number.
- The workspace reserved 8.7 to 8.9 MB: the pool's 8 MiB and the buffers of one scan. Before the pool had a size (section 8, point 3) one count on `small` reserved 67 MB.
- The bytes in use over the reservation are not the scan's: they are 0.04 to 20.8 MB, and they follow the query, not the texts. The most is the `contains` of two bytes on `small` that finds 719,458 spans: the count holds the list of found documents that the test itself collects, today's query for a pattern that most words match, and the store's cache of packed index blocks. Not split further.
- The scan of today is under 64 MiB on these three stores (F68 had 23 to 39 MB): the texts of real spans are far smaller than the batch. The kinds of section 2 are where it is not.
- CPU seconds are of the whole process for each call on a machine that other jobs used: a count of work, not a time. The streaming scan took about half of the scan of today on every store. Both read every text with a pointer for each query.

## 6. The planted bugs

`results/gate6-scan/planted-bugs.jsonl` (the script: `results/gate6-scan/plant.py`; `logs/plant.log`): 28 bugs planted one at a time in a scratch copy at `f5abf6b`, each with the runs that must catch it; the unchanged code passed all nine runs first. (The same 28 were planted at `3e1a2d9` too, before gate 5 was merged: 28 of 28.) **28 of 28 caught**, each by the first run that it names but one (a `prefix` that lets letters come before its first word passes the matcher test of made-up needles and fails on the stores by hand).

| The bugs that the brief of the step names | Caught by |
|---|---|
| A piece boundary off by one (a stretch of an owner one piece too long; the place of a pointer piece one too high; the block of the last document of a block) | the stores by hand (2), the unit test of the block reader |
| A pointer resolved twice | the stores by hand |
| A stitch across a seam missed (each part alone; positions that start again at a window; the words before the last word made from the bytes before it alone; the cut after a word that goes on) | the words of a text in parts (4) |
| The lease not charged (a whole block; the window of the zstd stream; the list of matches of a scorer; the bits of a scorer) | the budget test (the text of 6 MB), the unit test, the test of kept matches (2) |

The other 16: end bytes left out, today's answer taken for a candidate too, a dead document as a candidate, a seek that skips a found document, a long word with no position, the parity of waiting backslashes, a requirement counted twice at one position, `prefix` with letters before, the document that turns a list into bits lost, the walk that takes the wrong owner, a stream that never starts again, a value of the stored form (the entries of an object), the scan lock let go before the workspace, a text read to its first match only, the pool with no size, a refusal that does not ask the pool for room.

The first planted run (2026-12-05, before the merge of main, 26 bugs) caught 22. The four it did not catch are in section 8, point 4, with the test that each one got; all four are caught now.

## 7. The suites

All at `f5abf6b` (main `d76bd1f` merged), each run through the slot wrapper of the machine, `--test-threads=2`; the logs are in `results/gate6-scan/logs/` with their exit codes.

| Run | Result | Log |
|---|---|---|
| `cargo test --release -p magpiedb --test gate6_scan` (the nine tests of this step) | 9 passed, 0 failed, 2 ignored; exit 0 | `gate6-all.log` |
| the ignored failing-first control | fails, as it must; exit 101 | `failing-first.log` |
| the unit test of `store_stream.rs` | 1 passed; exit 0 | `unit.log` |
| the ignored test of the real stores | 1 passed; exit 0 | `real-stores.log` |
| `cargo test --release -p magpiedb` (the core suite, plain) | 466 passed, 0 failed, 30 ignored; exit 0 | `suite-plain.log` |
| `cargo test --release -p magpiedb --features pieces-default` | 466 passed, 0 failed, 30 ignored; exit 0 | `suite-pieces.log` |

**With the streaming scan wired in** (a scratch copy with the edits of `docs/gate6/scan-integration.patch`; the scan of every store of every test is then the streaming scan, also in the model test, which checks every text query a second time with the scan):

| Run in the scratch copy (exactly the diff of the patch file) | Result | Log |
|---|---|---|
| `cargo check --release --workspace --all-targets` | exit 0 | `integration-check.log` |
| the nine tests of this step | 9 passed, 0 failed, 2 ignored; exit 0 | `integration-gate6.log` |
| the core suite, plain | 466 passed, 0 failed, 30 ignored; exit 0 | `integration-suite-plain.log` |
| the core suite with `pieces-default` | 466 passed, 0 failed, 30 ignored; exit 0 | `integration-suite-pieces-default.log` |

Before main had gate 5, the same edits with no test changed gave 440 passed and 4 failed, plain and with `pieces-default`: the four tests of the scan of `scan.rs` itself (its batches in `tests/owners.rs` and `tests/pieces.rs`, the map of the resolver of `owners.rs`) and no other (`logs/before-gate5/`). The patch turns the reference on in those four.

**After the merge of main `6a9febc`** (the branch at `74a9e16`; the check and the first row were run on a trial merge with the same tree, `c887fb2`). Each run through the slot wrapper, `--test-threads=2`; the logs are in `results/gate6-scan/logs/main-6a9febc/`. The planted bugs, the peaks and the real stores were not run again: the merge changes no file of the step, and the store number is 14 as before.

| Run | The branch | With the edits of the patch |
|---|---|---|
| `cargo check --release --workspace --all-targets` | exit 0 (`check.log`) | exit 0 (`integration-check.log`) |
| the nine tests of this step | 9 passed, 0 failed, 2 ignored; exit 0 (`gate6.log`) | 9 passed, with `tests/owners.rs` 14 passed and `tests/pieces.rs` 27 passed, 0 failed; exit 0 (`integration-gate6-owners-pieces.log`) |
| the core suite, plain | 476 passed, 0 failed, 31 ignored; exit 0 (`suite-plain.log`) | 476 passed, 0 failed, 31 ignored; exit 0 (`integration-suite-plain.log`) |
| the core suite with `pieces-default` | 476 passed, 0 failed, 31 ignored; exit 0 (`suite-pieces.log`) | 476 passed, 0 failed, 31 ignored; exit 0 (`integration-suite-pieces-default.log`) |

Not run: the server and the packages (this step changes no file of theirs and no public call), `bench/magpie/run.sh` (the streaming scan is not in a search of the store), and no timed run.

## 8. What the runs found in the new code (each fixed, each with a test or a planted bug)

1. **A pair of a pair script lost a character at a window end** (first full run, 2026-12-04). The words before the last word of a window were made from the bytes before it alone; a pair of Thai or Korean shares a character with the next pair. `the_words_of_a_text_in_parts` found it at the first text with Thai (cut at byte 9). Planted bug 25.
2. **A full pool made a later reservation fail** (same run): a workspace of 336 kB refused where 287 kB answered. Every refused reservation asks the pool for room first now. Planted bug 26.
3. **The pool had no size of its own** (the real store `small`, 2026-12-05, before the merge of main): one count reserved 67,086,933 bytes, the whole workspace, and had 66,998,336 in use, where the scan of today had 40,040,261. The pool keeps 8 MiB now (D-g6s-13). Planted bug 27; the kind "pointers into 40 blocks" of the budget test.
4. **Four planted bugs were not caught** in the first planted run (22 of 26 were): matches of a scorer not reserved; a seek that skips a found document (a small segment has the bits at once, so no test walked a list); a requirement met by two words of one position counted twice (no needle that must not match); the scan lock let go before the workspace. Each has its test now (section 6).

5. **After the merges of main the reference had to be named again** (no fault of the new code; the tests changed): gate 4 answers a text with a pointer by its fast search, and gate 5 puts the count of the word limit and the fast prefix in front of the scan. The tests give the fast search no room and take the count away from the reference, so the reference is still a scan of whole texts. On stores laid out by hand, where the test cuts pieces inside words, the two ways of gates 4 and 5 gave another answer in one case each (`docs/gate6/scan.md`, "Open point for gates 4 and 5"); on the stores that the writer made, the query of the store as it is gave the same answer every time (105 filters, and the 30 queries of the real stores).

## 9. What is outside the workspace, and what is open

- Outside the lease, named in D-g6s-12: today's query and its scorer, the handles of the columns and word lists that Tantivy keeps for a segment, a store reader with its list of blocks, the zstd state of a whole-block unpack (not seen by the allocator of the tests), and the cache of packed index blocks of the store (16 MiB, its own bound). Measured above: at most 0.6 MB over the reservations for one count of the budget kinds.
- One reservation has no test of its own: the bytes of the list of a trace (D-g6s-14). A refusal of it is healed by a second try, so no run shows an error for it, and 16 KiB more or less are inside the 4 MiB that the bound allows outside the workspace.
- The limits of `docs/gate6/scan.md` ("Limits"): LZ4 blocks with no room, a zstd window larger than the room, a stream that must go back, results over half the workspace.
- CPU: not measured as a time. The streaming scan reads every text with a pointer for each part of a text condition and each field, as the scan of today does.
- Open point for gates 4 and 5 (not of this step): on stores laid out by hand with pieces cut inside words, the fast search (one case) and the count of the word limit of gate 5 (one case) gave another answer than a scan of whole texts (`docs/gate6/scan.md`, "Open point for gates 4 and 5").
- Not done here: the count of the workspace in a public report, an option for its size, the change of `crates/core/docs/agent-pieces.md` (it says how the scan works today; it changes when the patch is applied).
