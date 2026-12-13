# One pass for a word across pieces

**Recommendation for ANU-72.** Build a single unscored word query on format 14. Give it a block counter, a streaming scorer and an empty-list check before opening columns. Keep pieces opt-in. Test the faster off path separately. There is no timing verdict here.

Reproduced on `0dbd38f830cf224e3172781d8a639a0a3d4d4bba` on this arm64 Mac. The reference is F-GP-5 on `2eac00264464edd3db80c410f19dffcdce99ef11`. Both trees have identical `crates/core/src` and `crates/tantivy`. The reference had 70 of 108 word rows above 1.20 in instructions. My fresh base had 73. The last probe had **11**. All 864 case/mode answers agreed across both builds and both stores. These are warm instructions, including making and hashing the answers. Memory stalls, time, cold performance and Gate 6 acceptance are **not measured**.

Evidence and repeat commands are in [results/word-pieces](../../results/word-pieces/README.md). Run `python3 -I results/word-pieces/check.py` to check every row and print the counts. All locations below refer to the base unless stated. File paths under core are relative to `crates/core/src`.

## What costs the instructions

`Store::build` builds the input/output OR around two Scan queries (query.rs 1473–1514). A field without a recipe returns today's term scorer (scan.rs 234–249, 337–342). With a recipe, `FastWeight::word_scorer` sums two document frequencies to test for **all** documents. Otherwise its Boolean weight looks up both terms again (fast.rs 933, 1027–1045). It does not in general answer a count by addition. `Count` asks the outer weight (Tantivy `collector/count_collector.rs` 59–66 and `query/weight.rs` 110–117).

In `crates/tantivy/src/query/boolean_query/boolean_weight.rs` 51–99 and 337–400, empty and all scorers are special. Two plain terms can share one typed union. With at least two surviving children, an inner union forces the outer union to use boxed scorers. `union/buffered_union.rs` 45–128 and 265–284 fills a 4,096-document window, advancing once per input hit. The parent asks for the bits back as individual documents via dynamic dispatch, sets those bits again, then counts. Even a full inner window gets drained one hit at a time. There is no second pass over the stored text.

### Counted costs

The next table shows the **change** with pieces in millions of instructions per eight cases. Total is from clean binaries and `/usr/bin/time -l`. Other columns are estimates from a different counting build. Typed and boxed are exclusive refill bodies, including the calls they make to advance children, excluding nested refills. Walk is the rest of default Weight::count after subtracting instrumented children. Narrow includes choosing the start and direct tests, excluding nested reads. Columns combines time and ID opens. Lookups are calls to TermDictionary::get, including keys. FST is the change in their instruction cost. Other work includes setup, allocations, dispatch to workers and harness code. Do not sum across builds. Calibration and instrumentation can change code generation.

| Set | Query | Total | Typed | Boxed | Walk | Narrow | Columns | Lookups off→on | FST |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| small | word | 2.28 | -0.14 | 2.06 | 0.01 | 0.00 | 0.00 | 16→80 | 0.130 |
| WildChat | word | 3.13 | 0.01 | 2.30 | 0.01 | 0.00 | 0.00 | 32→256 | 0.309 |
| LMCache-new | word | 8.26 | 0.01 | 8.12 | 0.00 | 0.00 | 0.00 | 16→64 | 0.072 |
| SWE-smith | word | 8.70 | 0.06 | 8.16 | 0.00 | 0.00 | 0.00 | 48→192 | 0.194 |
| small | word_common | 79.25 | -4.43 | 95.07 | -9.08 | 0.00 | 0.00 | 16→80 | 0.075 |
| WildChat | word_common | 62.73 | 0.09 | 63.27 | 0.01 | 0.00 | 0.00 | 32→248 | 0.206 |
| LMCache-new | word_common | 14.87 | -0.02 | 14.85 | 0.00 | 0.00 | 0.00 | 16→64 | 0.060 |
| SWE-smith | word_common | 93.61 | 0.18 | 95.60 | 0.00 | 0.00 | 0.00 | 48→192 | 0.179 |
| small | word_miss | 2.56 | 0.00 | 0.00 | 0.00 | 0.00 | 0.61 | 16→80 | 0.025 |
| WildChat | word_miss | 1.73 | 0.00 | 0.00 | 0.00 | 0.00 | 1.27 | 32→256 | 0.099 |
| LMCache-new | word_miss | 0.26 | 0.00 | 0.00 | 0.00 | 0.00 | 0.00 | 16→64 | 0.027 |
| SWE-smith | word_miss | 0.70 | 0.00 | 0.00 | 0.00 | 0.00 | 0.07 | 48→192 | 0.077 |
| small | and_kind | 18.08 | 7.84 | 4.28 | 3.29 | 2.66 | 0.00 | 24→128 | 0.136 |
| WildChat | and_kind | 7.01 | -0.05 | 2.73 | -1.23 | 4.91 | 0.00 | 48→236 | 0.266 |
| LMCache-new | and_kind | 2.20 | -1.19 | 2.47 | -0.52 | 1.29 | 0.00 | 24→76 | 0.072 |
| SWE-smith | and_kind | 18.43 | 0.01 | 16.75 | -0.62 | 1.83 | 0.00 | 72→264 | 0.251 |
| small | not_kind | 4.15 | -0.45 | 4.22 | 0.00 | 0.00 | 0.00 | 24→96 | 0.116 |
| WildChat | not_kind | 5.22 | -0.06 | 4.19 | -0.02 | 0.00 | 0.00 | 48→283 | 0.324 |
| LMCache-new | not_kind | 9.15 | 0.02 | 8.92 | 0.02 | 0.00 | 0.00 | 24→72 | 0.064 |
| SWE-smith | not_kind | 17.20 | 0.07 | 16.90 | 0.00 | 0.00 | 0.00 | 70→215 | 0.207 |

- **Word and common word.** On LMCache-new, the same 173,258 and 319,294 postings were opened on each side. The boxed refill alone adds 8.12 and 14.85 million. The lookups add 0.072 and 0.060 million. SWE-smith has three segments on each side and the same effect. WildChat's 32 to 256 lookups matter on rarer words. It has twice as many segments and up to four times the lookups per segment.
- **Miss, newest 50.** No posting list opened on either side on any set. On small, repeat the old build with only the pool threshold raised (`serial.patch`). Off stays at 1.20 million. On falls from 3.77 to 2.01 million. That isolates about 1.75 million for the parallel path in this run. The second segment adds about 0.61 million in column work. Extra FST work costs 0.025 million. `search_query` passes count=false so `short` does not run (query.rs 841–854, 2367–2418). Two overlapping segments can dispatch workers before the miss is known. The pool's instruction count varies with other work.
- **AND.** There is a second cost in `NarrowWeight::answer`. In WildChat it adds 4.91 million, more than the 2.73 million boxed refill. In small one case has 450,207 input matches and no output matches. A single old input list becomes two lists on the large piece segment. Typed refill rises by 7.84 million across the eight cases. Avoid materializing and then walking that union in an intersection.
- **NOT.** SWE-smith adds 16.90 million in boxed refill out of 17.20 million total. Walk changes by only 0.005 million. Leave the existing exclusion semantics in place.

### What the lists contain

`shape.jsonl` walks the actual four lists separately. Each row below covers 80 case/segment pairs with pieces. The histogram counts how many pairs have zero through four nonempty lists. Overlap counts matching documents in **both** text fields, summed over cases, before any kind filter. No own/W overlap in one field occurred in these 400 pairs. This is a sample check of I2, not a proof for every writer.

| Kind | 0 / 1 / 2 / 3 / 4 | Exactly one text field | A full field | Input and output overlap |
|---|---|---:|---:|---:|
| word | 12 / 4 / 2 / 29 / 33 | 4 | 0 | 58,810 |
| word_common | 0 / 0 / 6 / 19 / 55 | 4 | 4 | 1,287,249 |
| word_miss | 80 / 0 / 0 / 0 / 0 | 0 | 0 | 0 |
| and_kind | 3 / 3 / 4 / 34 / 36 | 6 | 0 | 114,671 |
| not_kind | 6 / 7 / 4 / 29 / 34 | 7 | 0 | 107,603 |

Adding four frequencies would overcount by the last column. Field sums alone can answer few of the hits. A dense bit window avoids a segment-sized allocation. A sparse iterator or a single cursor can win where the word rarely occurs. A second on-disk index or a Bloom filter cannot remove the paid second union. There is enough evidence to try the reader first.

## The experiment

The patches are disposable. No engine change is part of this commit. `probe` substitutes one block union, field shortcuts and a miss check. It bypasses Narrow when it sees an eligible word part and leaves Boolean composition to Tantivy. The builder should preserve Narrow for other parts of a mixed query. The small AND is still 26.49 / 35.93 million off/on. `join` intersects comparable lists in a window. This gives 19.26 / 19.66 there, but WildChat off uses 16.35 million against 12.91 on base. `adaptive` also walks the shorter side when the lengths differ by more than eightfold. WildChat AND falls to 10.91 / 11.52. The ratio eight and the 1,024 key cutoff are trial choices. Recheck on unseen distributions.

All numbers below are millions of instructions per eight cases. The last two columns divide on by off **in the same build**. A miss uses newest 50. The others use count.

| Set | Kind | Base off | Base on | Adaptive off | Adaptive on | Before | After |
|---|---|---:|---:|---:|---:|---:|---:|
| small | word | 1.357 | 3.642 | 1.301 | 1.604 | 2.683 | 1.233 |
| WildChat | word | 1.481 | 4.611 | 1.092 | 1.409 | 3.114 | 1.290 |
| LMCache-new | word | 3.755 | 12.015 | 2.536 | 2.645 | 3.200 | 1.043 |
| SWE-smith | word | 3.997 | 12.693 | 2.793 | 3.045 | 3.175 | 1.090 |
| small | word_common | 54.570 | 133.818 | 31.899 | 32.048 | 2.452 | 1.005 |
| WildChat | word_common | 26.570 | 89.295 | 18.653 | 19.085 | 3.361 | 1.023 |
| LMCache-new | word_common | 6.551 | 21.425 | 4.524 | 4.607 | 3.271 | 1.018 |
| SWE-smith | word_common | 40.071 | 133.678 | 28.089 | 28.229 | 3.336 | 1.005 |
| small | word_miss | 1.204 | 3.766 | 0.422 | 0.451 | 3.127 | 1.068 |
| WildChat | word_miss | 8.624 | 10.356 | 0.446 | 0.521 | 1.201 | 1.166 |
| LMCache-new | word_miss | 1.442 | 1.706 | 0.424 | 0.437 | 1.183 | 1.032 |
| SWE-smith | word_miss | 11.621 | 12.322 | 0.469 | 0.502 | 1.060 | 1.071 |
| small | and_kind | 27.579 | 45.656 | 18.612 | 19.010 | 1.655 | 1.021 |
| WildChat | and_kind | 12.915 | 19.926 | 10.906 | 11.519 | 1.543 | 1.056 |
| LMCache-new | and_kind | 6.218 | 8.414 | 3.003 | 3.089 | 1.353 | 1.029 |
| SWE-smith | and_kind | 34.328 | 52.759 | 15.723 | 16.086 | 1.537 | 1.023 |
| small | not_kind | 12.550 | 16.698 | 12.007 | 12.382 | 1.330 | 1.031 |
| WildChat | not_kind | 13.572 | 18.794 | 12.736 | 13.198 | 1.385 | 1.036 |
| LMCache-new | not_kind | 14.342 | 23.488 | 12.524 | 12.672 | 1.638 | 1.012 |
| SWE-smith | not_kind | 27.723 | 44.919 | 24.663 | 24.906 | 1.620 | 1.010 |

The off store used fewer instructions in all 20 focused comparisons. Its largest new/old ratio was 0.9585. In the wider set, **18 of 108 off rows rose**. The largest increase was 1.167 on LMCache-new word_user threaded count. The two largest rises were threaded word_user and word_trace there. Both reversed in all three extra paired runs (follow.jsonl). Keep the first observations too. This is no proof of a latency win. Retain a plain-term fallback for any route that regresses under paired testing. Compare the faster off path too. Do not keep an expensive denominator to pass a ratio.

The probe does not implement reader memory leases, fallback on refusal, the complete weight API, production counters, or cold/remote admission. It uses ordinary postings, no new codec. It never writes the stores. Every measured segment had zero deletes. The same base loader made the stores for all builds. There was no update, old-binary, S3, fault, memory or recovery run.

## Build this on format 14

Keep the four fields. Change the reader only. A store grows by **0 bytes** because this changes no file. No background build, new compatibility number, extra term table or upgrade. Readers built before this change see the same files. Do not change the default.

1. In `crates/core/src/query.rs`, `Store::build` (1423–1514), keep the plain tokenizer, validation and error order. Specialize **one emitted token** on the input/output pair, after the empty and gap checks. A whitespace part can still be a phrase. Two tokens at one position are two requirements. Leave `errorText`, multi-token parts, contains and prefix alone. Keep text last. Make a query for one word across the two fields. Keep the old `any_of(Scan, Scan)` constructible on demand, including forced scan. Keep the same `Ask` and the searcher's snapshot. No lookup during filter construction.
2. Make a weight for scores disabled. In each segment use the existing `fast::has_recipe` per field (2315–2356). Only a definite no can eliminate W. An empty W dictionary also has no hits. Look up the token bytes once per necessary dictionary. Keep each hit as **its own** (reader, TermInfo), in four fixed slots. Do not make a second Term and Boolean weight to find it again. Use `read_block_postings_from_terminfo(..., Basic)` (`crates/tantivy/src/index/inverted_index_reader.rs`, 232–245). The reader knows whether to skip frequencies or expect none. Never reuse a text cursor for W. No positions, recipe expansion, owner reads or word cache are needed. Keep the existing pruning, fallback and work counters. Route scoring and unsupported methods to the old weight, including explain and query-term visitation.
3. Let I and O be the two separate sums of physical document frequencies. Use wide arithmetic. The writer marks own words first and emits unmarked pointer words once (`plan.rs` 457–475, `plan/budget.rs` 279–305). Each pair is disjoint by I2. The same document can match both I and O. Count live document copies individually.
   - Both empty gives zero. One physical list gives its ordinary scorer. Without deletions and with only one nonempty **field**, its sum is the count, even if both lists have hits. A field covering `max_doc` gives all documents and a count of `num_docs` when disjointness holds for all indexed versions. Never compare physical frequencies with the live count. For the first implementation disable both positive frequency shortcuts on any segment with a delete mask. Four common-word case/segment pairs with pieces had a full field. All were clean.
   - Otherwise open only present lists. Use one advancing window of 4,096 document numbers, aligned down from the smallest unconsumed document. OR decoded slices into 64 u64s. Each posting marks one bit. Skip empty windows. Take the tail that fits, save the first unused offset and advance a block only when consumed. The last block can be short or empty. `BlockSegmentPostings::open` already loads the first block (96–139), despite the comment above `docs()`. Never set a bit for padding or TERMINATED. Check the end in wide arithmetic.
   - Count by popcount. With deletions, first walk set bits through the snapshot's `alive_bitset`. Later, if it pays, AND with the corresponding live bits before popcount, including the last partial word. Use a public checked accessor or add one to our Tantivy. A block known clean needs no mask. For lists and parents, emit increasing IDs once, leave ordinary deletion filtering at the collector, and retain the current bit and the unconsumed tail across advance, seek and fill_buffer. Never popcount a consumed prefix. Use the default safe seek_danger until tested. Return real empty and all scorers when proved. The collector still decides order, ties and cursors.
4. For a positive key, keep the cheap empty-key check first. `narrow.rs` 124–273 already pays for selecting starts. Avoid an extra set of probes when it chooses whole. Pass the local lookups to the new whole scorer, with the same segment, field and word. Keep the paid direct path for selective keys and phrases, especially when it can skip most of a big list. Do not widen eligibility across an AND, OR, NOT or time range. For comparable, broad lists try a window at a time. Intersect with a positive key, or remove a negative key by AND-NOT **inside the word matches**. Iterate key docs in the window and test the word bit, or combine masks. Skip to the next relevant block. Compare against simple intersection for sparse inputs. Keep `excluded.rs` and the old exclusion contract for general NOT. Only fuse a recognized expression with exactly those operands. For pure OR of two words, flatten into the same window if measured work warrants it. Deduplicate across words too. Bound fan-in and retain Boolean fallback for arbitrary trees.
5. For a top-level word list, prove an empty segment before `TopByTime` opens time and both IDs (`query.rs` 2367–2435, 2537–2560, 2633–2647). For a small warm local index, test for any physical hit and stop at the first. A positive is only a candidate. Reuse lookups on a hit if cheap. No worker for an empty batch. Cap the preflight as in `short`, and require warm local terms as in `termfile.rs`. The probe did this eagerly for every segment. Do not ship that on cold disk, S3 or many segments. It can serialize downloads and touch segments the time order would skip. For those paths keep time pruning and make a visited empty scorer skip opening the IDs. Test the cost of a hit and a miss separately. Do not cache query text or answers across calls.

### Bound the work

The bits alone cost 512 bytes. Charge the fixed slots, container capacity, cursor heap, mask and return buffers before construction. Lease until the last scorer drops. No bitmap of max_doc and no Vec of all matching documents. Share the existing R account (64 MiB per store, 16 MiB search within it). The direct account is 4 MiB. Keep the scanner's separate S account (64 MiB), writer W (128 MiB) and packed cache (16 MiB) unchanged. See `crates/core/docs/agent-pieces.md` 133–150 and 217–229. Measure heap and stack for nested queries and simultaneous workers. Do not turn a parallel query into one budget per thread.

`packed.rs` can copy a whole multi-block list. A small cursor does not bound this copy. Preflight ranges for held owned buffers including remote reads. If charging the peak will not fit, drop the tentative state and ask the old path before emitting a hit. Keep the old exact scan on refusal. Do not catch I/O or corruption as an empty result or a budget miss. No unpaid direct work. Charge LOOK, OPEN, SEEK, decoded blocks and loops before doing them via `prim.rs` if used in the direct path. A fuel stop does no speculative work. No fresh long-lived cache is required. If term metadata is ever kept, scope it to the immutable segment and full field/token identity. Never reuse a live count or mask by segment ID. Deletions can change without a new segment ID.

## What should still lose

The last probe, pieces on divided by pieces off, in **instructions**. Each cell gives count / newest 50 / threaded count. Bold marks risks above 1.20. The table is a forecast of where to look in the **time** run. It cannot decide that run.

| Kind | small | real-wildchat | real-lmcache-new | real-swe-smith |
|---|---|---|---|---|
| word | **1.233** / **1.248** / 1.091 | **1.290** / 1.098 / 1.067 | 1.043 / 1.006 / 1.014 | 1.090 / 0.992 / 1.082 |
| word_trace | 1.082 / **3.157** / 1.017 | 1.139 / 1.137 / 0.968 | 1.117 / 1.002 / 1.014 | 1.144 / 0.960 / 0.996 |
| word_user | 1.133 / **1.694** / 1.094 | **1.260** / 1.061 / 1.099 | 1.060 / 1.004 / 1.015 | 1.121 / 0.963 / 1.026 |
| word_hour | 1.160 / **1.724** / 1.187 | **1.356** / **1.233** / **1.307** | 0.899 / 0.962 / 0.998 | 0.841 / 0.924 / 0.866 |
| word_common | 1.005 / 1.068 / 1.017 | 1.023 / 1.017 / 1.047 | 1.018 / 1.013 / 1.034 | 1.005 / 0.999 / 0.992 |
| word_miss | 1.170 / 1.068 / 0.992 | **1.457** / 1.166 / 1.031 | 1.078 / 1.032 / 0.996 | 1.156 / 1.071 / 0.996 |
| and_kind | 1.021 / 1.094 / 1.047 | 1.056 / 1.050 / 1.120 | 1.029 / 1.002 / 1.035 | 1.023 / 1.020 / 1.075 |
| or_words | 1.021 / 1.077 / 1.030 | 1.061 / 1.040 / 1.042 | 1.014 / 1.008 / 1.005 | 1.020 / 1.022 / 0.998 |
| not_kind | 1.031 / 1.150 / 1.056 | 1.036 / 1.085 / 1.080 | 1.012 / 1.010 / 0.992 | 1.010 / 1.012 / 0.998 |

- **word.** Count on small and WildChat is still risky. List opens, lookups and extra segments matter when there are few postings. Small newest is also at risk. Threaded work looked closer because both sides make a pool for each call (`store.rs` 1299–1305).
- **word_trace and word_user.** Expect count and threaded count mostly within the line. WildChat user count is a risk. A selective key can still open several word lists if the planner drops the direct path. Small newest is the larger risk. On the original small trace list, the on count of instructions dropped from 14.70 to 5.53 million with the worker pool disabled. Off stayed near 4.63. On small user it dropped from 37.86 to 28.08 million. Test a bounded local short-list path driven by the key. Keep the original time order and count/cursor contracts.
- **word_hour.** WildChat is over in all modes and small in newest. Its range reads the time column and seeks the union. The flat OR does not remove that work. The WildChat newest ratio of the base still exceeds 1.20 with the pool off (89.91 / 70.05 million). Measure range initialization, seeks and column reads separately before changing range evaluation.
- **word_common.** Expect the strongest count and threaded gain. Newest still visits the hits. Compare a specialized `fill_buffer` to today's typed union on plain data. Benchmark the dense case separately before adding a dense codec.
- **word_miss.** Newest can avoid columns and the pool on warm local stores. Count on WildChat is still exposed to more dictionaries in more segments. Keep a bounded per-segment indication of empty W only if the existing recipe check is insufficient. Measure hits, misses and cold reads separately before any negative filter. A false negative would lose a span.
- **and_kind, or_words, not_kind.** All three modes were below the line on these four sets. AND needs the skew check. OR still has a parent union between words. NOT still walks candidates. Test very common words and an exclusion matching almost all documents.

The saved protocol also names `word_session` when present (`2eac0026:bench/gate6/run.py` 90). Include it on applicable sets in the real run. No measurements here for that kind, heavy, real-lmcache or real-swe-smith-full-history. Predict the same risks by selectivity and segment count on those sets. There is no numeric projection for them.

## Order of work and tests to break it

1. **Lock the baseline.** In a new core test compare plain, forced scan and the new query over identical calls. Run the old code first. Count lookups, posting opens, decoded blocks, typed/boxed refills, live-mask reads, columns and pool submissions. Make tests fail on the old extra work, with the same correct answers. Keep a counter that proves the new branch ran. Test both the real repeat rule and forced cuts (`CUT_ALL`). Check the index itself via `tests/shared/invariants.rs` 133–148. Retain fast, direct and scan coverage floors.
2. **Ship no shortcut until the truth table holds.** Generate disjoint own/W pairs in each field, independently across fields, including a hit in both, a pointer-only field, no W, no recipe, a word absent in just one segment and repeated copies with equal IDs. Include actual postings with positions on own and Basic on W, Unicode and JSON escape variants. Randomize against sorted set union. Plant adding all four frequencies, dropping W, using input W for output, reading W with the own option and testing the writer switch on a mixed store. Each must fail on an answer or on an expected read.
3. **Implement the cursor and count together.** Exercise empty, sparse, full and alternating blocks. Test document IDs around 63/64, 127/128, 4095/4096, a skip over several windows, partial tails and the last legal document. Compare advance, seek, seek_danger, fill_buffer, count, for_each and the same scorer inside intersection, OR and exclusion. Plant losing the first decoded block, rereading the boundary, clearing a partly consumed bucket, skipping a hit after seek, returning a short buffer early and duplicating the current doc. A list test must check every ordered row and the next cursor, ties across segments and several pages.
4. **Exercise the snapshot.** Commit owners, then pointers in a different segment. Hold an old reader. Upsert the owner and move it across hours. Delete a hit, a non-hit and a whole trace. Rebuild, drop an hour, merge and reopen with the other option. Include a new delete mask on the same segment ID. Check the old reader before refresh and the new one after it. Test a physical sum equal to the live count with one deleted hit and one live miss. Plant the live-count all shortcut, a stale mask and a missed last partial block. Run `tests/{model,pointers,fast,copies,fixtures,compat,limit}.rs`, list reference tests, threaded count, trace/session joins, sums, and delete by filter including replay. Open the same v14 stores with a previous released reader. Hash files before and after read-only use.
5. **Add filtering and list pruning separately.** Compare direct, whole, scan and off on either side of both cutoffs. Include zero keys, a rare key with a common word, a word on only one side and intersecting time ranges. Plant using a sibling OR's key, treating a positive preflight as a hit, discarding a tied time segment and using raw MustNot on a composite. Test first and later pages. Compare mapped cold and warm files, owned reads and bucket request counts. Force actual read errors, including one on W. Preserve error order for refused queries. A missing dictionary entry and a failed read must have different outcomes.
6. **Prove limits and rerun.** Exercise simultaneous callers on small and large segments. Refuse each reservation, exhaust fuel before each read and drop a partly read scorer. Check return of leases, allocator peaks and no extra cold reads in `tests/{alloc_whole,alloc_direct,budget,admission,fuel,cold_reads,ids_owned,gate6_alloc}.rs`. Plant one late or short charge, one lost lease and one read after a stop. First run the unchanged test build in the same setup. Record the failing test for each plant and rerun the relevant existing plants after the last fix. Check the full release suite, both pieces settings, answer benchmarks and the Gate 6 default-path controls. Only then run the frozen protocol on a quiet machine. Check every required kind and mode on every applicable set against its own off build. The target is at most 1.20 for the sum of warm per-query medians in each row. Do not average away a loss.

High confidence in the cause and the format-14 direction. Medium confidence in which rows will cost more on a quiet machine. Keep acceptance open until the implementation has both the correctness and resource tests and the full time run.
