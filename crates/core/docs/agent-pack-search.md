# The search inside packs, with no store (ANU-157, gate 6a)

Read `pack-design.md` first: section 8 is the search. Then `agent-pack.md` (the reader). This page has the facts
of the code. At gate 6a no store used the module. Since gate 6b a store asks its packs through it
(`agent-pack-store-search.md`), in every build since the format step (gate 10). The module itself changes no file
format.

## What is built

A library that counts the rows of a set of open pack files that meet a filter. It is sections 8.1 to 8.3 of the
design for counts and filters, and change (a) of revision 4: several packs are asked at once.

| file | what |
|---|---|
| `src/pack/search.rs` | the question, the lists, the look at texts, the count |
| `tests/pack_search.rs` | every test of this page |
| `src/pack/mod.rs` | one line: `pub mod search` |

**Not here:** the store, `Texts`, snapshots, the live rows, the work limit, the lists of newest spans, the memory
account of 8.6. They are gates 3, 6b and 7.

## How a count runs

1. `Question::new(&Filter)` reads the filter of the engine into a tree. It refuses what `Store::build` refuses.
2. For each pack, `Question::lists` asks the lists. It gives two sets of rows: SURE and MAY.
3. `Asked::frames` names the frames that must be opened, and `Asked::work` their plain bytes. No frame is read yet.
4. `Question::look` opens one frame and says which of its MAY rows match.
5. `count` does 2 to 4 for every pack, on a bounded number of threads, and adds up.

Steps 2 to 4 are public, one by one. Gate 7 needs them: the work limit sits between 3 and 4, and a list of the
newest spans calls 4 frame by frame.

## What the caller gives

The search knows pack files only. Three things come from the documents of a store, so the caller gives them (the
trait `Rows`):

- `dead(pack)`: the rows that no live document names. A set.
- `start(pack, row)`: the start time of a live row. Asked only for a frame that a border of a time range cuts.
- `fact(pack, filter, inside)`: the rows of `inside` that meet a condition on facts (`kind`, `userId`, ..).
- **The `errorText` of a level is a condition of its own** (`facts_of_level`, D-pack-int3-2). It can be refused, so
  the caller asks it only of segments that have a row of `inside`.

## Two readings of section 8, and the one taken

| # | place | two readings | taken |
|---|---|---|---|
| 1 | 8.2 step 1, "the other conditions first" | all facts become one set INSIDE before the text; or facts are leaves of the filter tree | leaves of the tree. A flat filter gives the same as INSIDE. `or` and `not` over a text need the tree |
| 2 | 8.2 step 1, time | every row time comes from the columns; or the frame times of the directory answer whole frames | the frame times first. Only a frame that a border cuts asks the caller for row times |
| 3 | 8.3, "less the dead ones" | count, then take the dead rows away; or the dead rows leave before the lists | they leave first. Else `not` would count a dead row, and a dead row would open a frame |
| 4 | 8.2 step 3, two words at one position | follow both words through the longer lists; or one of them | one, the rarer. Such a part is never SURE from the lists: its text is looked at |
| 5 | 8.2 step 5, popular blocks | a block is read for every part; or only when rows are still not sure | only then |
| 6 | 8.2 step 6, "shared text is looked at once" | the trial's search for a needle in the bytes; or the words of each piece of text once | the words once. The state of the match is kept at each place where a later row stops sharing |
| 7 | 8.2, "a lookup with no memory left" | wait for memory; or go on without the set | go on: the key counts as not common (8.6). The bound is `Limits::sets` |
| 8 | 8.1, "the words, positions and refusals come from the parser of the engine" | call the engine's code; or a copy | a copy, see D-pack-6-2 |
| 9 | 8.3, a damaged pack under `not` | no row; or an error | an error of the whole call (rule 5 of section 0) |

## Decisions

- **D-pack-6-1.** The search has its own tree (`Cond`): `and`, `or`, `not`, a part of a text, a time range, a
  fact. `Question::new` makes it from a `Filter`. The JSON shape of a filter does not change.
- **D-pack-6-2.** The rules of the engine are copied, not called: how a text becomes parts (`Store::build`), and
  when a part matches a text (`scan_stream::Matcher`). Why: both stand in files that this gate must not touch, and
  the match state must be copied at a cut. A test compares counts with a real store.
- **D-pack-6-3.** Every condition gives SURE and MAY for a pack. `and` cuts both. `or` joins both. `not` turns
  them: its SURE is what is not MAY below, its MAY is what is not SURE below.
- **D-pack-6-4.** A row whose document is dead is in no set. A pack with no live row inside costs no read.
- **D-pack-6-5.** In an `and`, the time range goes first, then the facts, the nested `and` and `or`, the texts,
  the error text, and `not` last. Each sees only the rows that are left. With none left, no list is read.
- **Why this order** (changed by D-pack-int3-2): it is the order of `build_live`. A condition that can be refused
  is not asked when an earlier one left no row.
- **D-pack-6-6.** The threads are made for the call (`std::thread::scope`), at most `Limits::threads`. Each takes
  the next pack. The count is a sum, so the order does not change it. Of several errors the one of the first pack
  is given. Changed by the fixes of the review: the section "After the review" below.
- **D-pack-6-7.** The error type is `search::Error`: `Query` (a refusal, the text of the engine) or `Pack` (a
  `Fault`). Gate 6b maps it to the error of the store.
- **D-pack-6-8.** Words are made only where a part can be (after gate 10). `Anchor` looks in the bytes for the longest
  run of ASCII letters and digits in a word of the part. `State::feed` makes the words around each hit, and the first and
  the last words of each piece, because a part can go over a cut.
- **When every word is made:** a part with no ASCII letter or digit, more than 8 parts (`MAX_ANCHORS`), a frame whose mask
  has a special character that becomes a letter of the needle, and a pack with an older tokenizer number.
- **D-pack-6-9.** The work is counted, not timed: pages, frames, plain bytes, bytes of text whose words were
  made, rows looked at (`Work`).

- **D-pack-6-10.** Two lines outside the named files: `pub mod search` in `pack/mod.rs`, and the name `search` in
  the door `internals::pack` of `lib.rs`. `read.rs` and `format.rs` are not changed.

## The API

All of it is behind `magpiedb::internals::pack::search`. It is not an API for users.

| name | what |
|---|---|
| `Question::new(&Filter)` | the tree. `Error::Query` with the words of the engine for a text that the engine refuses |
| `Question::lists(pack, i, rows, limits, work)` | `Asked`: SURE, MAY and the sets of each leaf. `None`: no row can match |
| `Asked::frames(pack)`, `Asked::work(pack)` | the frames to open, and their plain bytes |
| `Question::look(pack, asked, frame, work)` | the MAY rows of one frame that match |
| `Question::rows_of(..)` | the rows of one pack that match: `lists`, then `look` for each frame |
| `Question::count(packs, rows, limits)` | the count over all packs, on threads, and the `Work` |
| `Rows` | what the caller gives: `dead`, `start`, `fact` |
| `Limits` | `threads` (start value 4, at most `MAX_THREADS`, 8), `sets` (start value `MAX_SETS`, 48 MiB), `states` (start value `MAX_STATES`, 8 MiB) |

## How SURE and MAY come from the lists

One part of a text is a list of words with offsets (`Need`, from the engine's `needs_of`).

1. **List 1, each word.** A whole word is one page. A piece (`prefix`, `contains`) walks the names: from the
   page of the piece on for a start, every page for a piece inside a word. MAY is cut by the rows of each word.
2. **One word alone** is exact: SURE is MAY. No frame opens.
3. **Lists 2, 3, ..** for words at offsets that follow each other. A common key gives exact rows. A key that is
   not common gives the rows of its runs that have both parts: MAY only.
4. **SURE** is the rows of the common keys of the list that holds ALL words of the part. A part longer than
   the lists of the pack has no SURE from them.
5. **A word that is not common** has no number, so no longer list knows it. Its rows stay MAY.
6. **Popular blocks.** When rows are still not sure, the words of each block are made. A block that has the part
   gives it to its rows.

**The walk over every name is left out** when the rows that are left stand in one or two frames (`few`), and
the part has more words. Their text says it for less. The trial had the same rule.

## The look at texts

- A frame is unpacked once for all parts that are still open for one of its rows.
- The words come from `WordTokenizer`, then the two filters of `analyzer()` by hand (`Words::feed`). Why by hand:
  a piece of text must say how many positions it takes, also for a last word that is too long to index.
- The words of each rest of an input are made once. At each place where a later row stops sharing, the state of
  the matchers is kept (`State`), and that row goes on from it.
- A kept state goes away when the last row that needs it took it.
- A kept state is small (`Saved`): the parts that are found, and the first positions that later words can still add to.
- The kept states of a frame have a bound (`Limits::states`). A row whose state had no room reads its shared start again.
- When every open part is found, no more words are made for that text.
- The output is a text of its own, and only for the parts that the input has not.
- A part on one side (`Part::side`, ANU-162): the input alone says it and its output is not read, or the output alone. A part of the output counts as found in every input, so no word of an input is made for it.
- The lists and the popular blocks never make a row SURE for a part on one side: they say "the input or the output". Every row that MAY have it opens its frame, under the work limit of the store.

## Tests

`cargo test --release -p magpiedb --test pack_search -- --nocapture` prints every count below. Made-up text only.
The counts are of the code before the fixes of the review. The tests of the review: `tests/pack_search_control.rs`.

| test | what it holds | counts of one run |
|---|---|---|
| `random_questions_have_the_count_of_the_control` | every question five ways: the control, each pack row by row, the count on one thread, the packs in another order on 2 to 8 threads, no room for a set | 12 worlds, 3,884 rows, 787 dead; 2,640 questions, 136 refused by both, 990 with no row |
| `the_counts_are_the_counts_of_the_engine` | the same texts in a small store with no pack: `Store::count` | 450 questions, 20 refused with the same words, 284 with a row |
| `the_packs_of_the_second_writer_have_the_count_of_their_texts` | 8 files of `writer.py`, one with lists that are left out | 1,162 questions, 796 with a row |
| `a_pack_with_no_row_inside_costs_no_read` | a time range, or only dead rows: no page, no frame | 17 of 17 packs left out |
| `one_word_opens_no_frame` | a word, a piece, several words: list 1 alone | |
| `a_damaged_pack_is_an_error_also_under_not` | a changed byte in every frame, or in the names: an error, never a smaller count | 300 phrases |
| `a_set_of_another_size_is_refused` | a set of the caller that is too short | |
| `a_word_of_1023_bytes_is_found_by_its_start_and_its_middle` | the case file of the limit of the format | |
| `the_shared_query_examples_are_read` | each filter with a text of `testdata/query-examples.json` becomes a tree | |

Three unit tests are in `search.rs`: the words of `Words::feed` are those of the analyzer; pieces cut after a
plain sign give the words of the whole text; the copy of the matcher says what `scan_stream::Matcher` says.

**The control** (`World::holds`) has its own copy of the match rule and of the refusals. It reads the source
texts with `internals::analyzer()`, never a pack.

**What the random questions are:** 9 kinds of text (word, words, phrase, prefix, contains, not there, words
apart, long words, not ASCII) and 10 shapes (text; with a time range; with a kind; `not`; `or`; two texts; text
and `not`; a random tree; a time range under `or`; `not` of `or`). The test fails when a kind was asked under 50
times or never had a row.

**Words of 1,023 bytes.** The tokenizer gives no word over 381 bytes (127 letters that grow), so no made-up text
has one. The questions have words of 255, 256, 300, 381 and 1,023 bytes. The pack with a word of 1,023 bytes is
the case file `65-limit-the-bytes-of-a-word.pack`.

**More worlds:** `PACK_SEARCH_SEEDS=12..160` ran once: 148 worlds, 49,390 rows, 32,560 questions, all equal. It
took 220 s on a cloud machine that was not quiet: not a result.

## After the review (the fixes, `review/pack-search-fixes.md`)

The review is `review/pack-search.md` on the branch `claude/review-pack-search`. Its tests are in
`tests/pack_search_control.rs`. What changed in the code:

| what | now |
|---|---|
| threads of a count | the caller takes packs too. A thread that the system refuses is not needed: the others go on |
| most threads | `MAX_THREADS` (8), also when `Limits::threads` says more |
| an error | no pack is taken after the first pack that failed. The error is the one of the first pack, in every run |
| `Limits::sets` | one room for a question on one pack: the sets of the chains in work, and the sets that `look` needs |
| a chain (`Chain`) | holds `rare` and its common keys, not `all`. With no room for `rare` the chain is not made |
| a leaf after the lists (`Kept`) | no set for an exact leaf on the trunk, one set for a part there, `Text` with no room |
| equal parts of a text | asked once |
| a kept state (`Saved`) | the found parts and the live first positions only. Under `Limits::states` for a frame |
| a row with no kept state | reads its shared start again (`Unpacked::input`). `Work::read_again` counts those rows |
| the levels of a filter | `Question::new` asks `Filter::check_depth` first: 32 levels, the words of the engine |
| two refused texts | the text of a level is read before its nested conditions, as the engine does |

**The trunk** is the path from the top of the filter through `and`s only. Every row that is open at the end came
through each leaf there. So an exact leaf on the trunk holds for every open row, and needs no set.

**Why a chain needs no `all`.** `part_rows` cuts MAY by the rows of a chain when the chain is made. From then on
only rows of MAY count, and for those "rare on one side and there on the other" is "rare on one side".

**What is not under `Limits::sets`:** under 20 working sets of the condition in work, 3 for each level of the
filter, and one set for each fact or time range under an `or` or a `not`.

**The copies of the lines that the two plant scripts change** moved: `results/pack-search/plant.py` and the
reviewer's `plant.py` do not find all their lines in the fixed code. `results/pack-search-fixes/plant-review.py` plants in
the fixed code.

## The planted bugs

`python3 results/pack-search/plant.py` plants one change at a time in `search.rs` and runs `pack_search`, every
test to its end. The last run is `results/pack-search/planted.json`. Short names: R = `random_questions..`, E =
`the_counts_are_the_counts_of_the_engine`, W = `the_packs_of_the_second_writer..`.

| # | the bug | tests that fail |
|---|---|---|
| 1 | a dead row is not taken out | R, `a_pack_with_no_row_inside..` |
| 2 | `not` keeps SURE and MAY as they are below it | R, E, W |
| 3 | the end of a time range is inside it | R, E |
| 4 | a frame that a border of a time range cuts is taken whole | R, E |
| 5 | a popular block gives rows that are not inside | none: see below |
| 6 | the output of a row is not looked at | R, E, W |
| 7 | the positions of a piece of shared text start at 0 again | R, E, W |
| 8 | a match that ends with the last word of an input is lost | R, E, W |
| 9 | the rows of a longer list are sure when it has not all words of the part | R, E |
| 10 | a piece at the start of a word finds only the whole word | R, E, W, `a_word_of_1023_bytes..` |
| 11 | in an `or`, a row that MAY meet one branch is not asked of the next | R, E, W |
| 12 | the rows of a key that is not common are sure | R, E, W |
| 13 | a word that is not common on the second side is forgotten | R, E, W |
| 14 | the last pack is not asked when several threads run | R, E, and three more |
| 15 | a piece inside a word is looked for from the page of the piece on | R, E, W |
| 16 | a fact of the caller is not cut to the rows inside | none: see below |
| 17 | an `and` takes MAY of its last condition as it is | none: see below |
| 18 | the answer of the first part of a text is given for every part | R, E, W |
| 19 | a popular block gives its rows also when it has not the part | R, E, W |
| 20 | the walk over the words that start with a piece ends one page early | R, E, W |
| 21 | the row that owns a shared byte is found one row too far up | none: see below |
| 22 | a sure row is also a row to look at | R, `one_word_opens_no_frame` |
| 23 | a frame whose latest time is the start of a time range is left out | R, E |
| 24 | two chains of words are joined though the second does not go on from the first | none: see below |
| 25 | a word too long to index at the end of a piece takes no position | R |

**20 of 25 caught.** Five changes fail no test. For each I found a reason why it changes no answer. That is my
reading of the code, not a proof:

- **5, 16:** a leaf gives rows outside the rows it was asked for. Every level is an `and`, and it cuts them again.
- **17:** the last condition of an `and` saw only the rows that were left, so its MAY is inside them. It needs
  bug 16 at the same time to give a wrong count.
- **21:** the state is kept under another row, at a place where that row has made no word yet. It is the same state.
- **24:** after one chain for each offset is kept, two chains that start one word apart always go on from each
  other. The test of it in the code is a guard that cannot fail today.

## Report

### What is built

- `src/pack/search.rs`: counts and filters over open pack files. A word, several words, a phrase, a prefix,
  `contains`, `not`, `or`, two texts, a time range, a fact of the caller.
- Change (a) of revision 4 for counts: the packs are asked at once on a bounded number of threads.
- The steps are public one by one, so the work limit and the lists of newest spans fit in (gate 7).
- `pack-design.md`, revision 4: section 0.1, section 8.7, section 13.

### Test counts

- 9 tests in `tests/pack_search.rs`, 3 unit tests in `search.rs`. All pass.
- 2,640 random questions against the control, 450 against a real store, 1,162 on files of the second writer.
- 0 wrong counts. 0 counts that changed with the order of the packs or the number of threads.
- 25 planted changes: 20 caught, 5 change no answer (the table above).

### What ran before the last push

- `cargo test --release -p magpiedb -- --test-threads=4`: every test file passes but `tests/upgrade.rs`, where the
  two tests that are known to fail for root in a container fail (`a_cleanup_that_fails_does_not_hide_the_cause`,
  `check_only_reads_and_every_command_removes_a_leftover`). Cargo stops there, so the files after it ran by name.
- `pack_read`, `pack_write`, `pack_read_write` and `pack_search` pass. `pack_search` also passes with `test-next-format`.
- `cargo check --workspace --all-targets`: no error, and no warning from `search.rs` or `pack_search.rs`.
- One cloud machine, 4 CPUs, as root. Not run: the Node, Python and server tests (no query shape changed).

### What is NOT done

- **No time is measured.** Nothing here says that a count is fast.
- **The needle is the longest word, not the rarest.** The trial took the word with the fewest rows. The times of gate 0
  are the trial's, not this code's.
- **No work limit** (8.4), **no memory account** (8.6). Since the fixes of the review, `Limits::sets` bounds the
  sets of one question on one pack, and `Limits::states` the kept states of one frame ("After the review").
- **No list of newest spans, no list of traces, no count of traces.**
- **No live rows.** Change (b) of revision 4 is not built.
- **Not the search pool of the process.** The threads are made for the call.
- **A pack with an old tokenizer number** (3.12): the search has no way that uses no list. Gate 8.
- **A pack that was made again with empty rows** (3.14) is not in the tests: the writer cannot make one. The
  search never reads the text of a dead row.
- **The popular blocks** are searched word by word, with no anchor.
- **`crates/core/AGENTS.md` does not name this page.** That file was not mine to change.
- **No real data set was read.** No review by another builder yet.

### What gate 6b must know

- **Give the search three things** (`Rows`): the dead rows of each pack, the start of a row, the rows of a fact.
  The start is asked only for a frame that a border of a time range cuts.
- **A row is dead when no live document names it.** A row of a replaced span must be in `dead`, or it counts.
- **A fact is a `Filter` with no text, no time range, no `and`, `or`, `not`.** `errorText` is a fact: the error
  is in the document, not in a pack. It comes alone, after the texts. The search does not test if the engine would
  refuse it.
- **The time range trusts the frame times** (3.4). They hold for rows with a document. So the times that
  `start` gives must be the times that the writer of the pack got.
- **The same answer, not the same refusals.** A pack has no limit of 16,384 words for a `contains` of several
  pieces (`contains::MAX_WORDS`). A store with packs answers where the control refuses. Design 8.4 says so.
- **Two copies of rules** are in `search.rs`: `parts` (of `Store::build`) and `Match` (of
  `scan_stream::Matcher`). A change of the engine's rule changes them, and the control of `pack_search.rs`.
- **Map the error.** `Error::Query` is `InvalidQuery`. `Error::Pack` is a damaged or lost file: the error of the
  call, never an empty answer.
- **Never both for one span.** The live part must leave out documents with `pk_row`, and the pack part counts
  only rows with a live document.

### What gate 7 must know

- **The work limit goes between `lists` and `look`.** `Asked::work` is the plain bytes of the frames that will
  open. The tests hold that it is what `look` then opens.
- **The newest spans:** `Asked::frames` gives the frames of a pack. Sort them by `Pack::frames()[i].latest` and
  call `look` frame by frame. `Asked::sure` has the rows that need no frame.
- **Groups of packs** (8.7, a) must come from the times of the packs, not from which thread ends first.
- **`Work` is per pack and adds up.** It is the same in every order. A refusal must stand on it.
- **Memory:** an `Asked` holds SURE and MAY of the pack, and for each leaf what `look` needs (`Kept`): no set, one
  or two. They are under `Limits::sets`, but for a fact or a time range under `or` or `not`. `look` holds one
  unpacked frame and the kept states (`Limits::states`).
- **Measure before a promise.** Gate 10 did: with every word made, 86% of the busy time of a slow count was the
  tokenizer. The needle search of the trial is built since then (D-pack-6-8).
