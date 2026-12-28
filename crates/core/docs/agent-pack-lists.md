# Lists, the work limit and the memory of packs (ANU-157, gate 7)

Read `pack-design.md` first: sections 7, 8 and 13. Then `agent-pack-search.md` (gate 6a) and
`agent-pack-store-search.md` (gate 6b). This page has the facts of the code of gate 7, its decisions, and at its
end the report.

Packs exist only in a build with the feature `test-next-format`. No public option makes a pack.

## What is built

| file | what |
|---|---|
| `src/packs/account.rs` | the memory account of the packs of the process (8.6): `Account`, `Lease`, the lane |
| `src/packs/ask.rs` | two ways to ask the packs: every row in two rounds, or the best rows by time in groups. The work limit. The packs on a thread next to the live part |
| `src/packs.rs` | the reader of a pack is memory of the account: `Open::pack` gives a `Loaded`, and a reader that nobody uses can go |
| `src/query.rs` | `build_parts`; `search_query` makes a list of each side and cuts the page from both |
| `src/pack/search.rs` | `Asked::bytes`, `Question::working_sets`, `PART_PAGES`, a repeated word read once |
| `src/store.rs`, `src/store/delete.rs` | `Options::pack_scan_bytes`, the limit in each view, lifted at a replay; test doors |
| `src/piece_memory.rs` | the phase `Packs`, for the allocator of the tests |
| `tests/pack_lists.rs`, `tests/pack_lists_memory.rs` | the tests of this page |

**Not here:** purge and packs made again (gate 8), copies (gate 9), any time (gate 10).

## How the packs are asked

`PackRows` (gate 6b) is still a query of the span index. Its answer is a set of rows for each pack. Gate 7
changes how the answer is made. There are two ways (`Want`).

### Every row: two rounds (`Want::All`)

For a count, a list of traces, a sum, an export, a delete: every caller but a list of spans.

1. **Round 1, the lists.** Each pack with a live row is opened, and `Question::lists` runs. No frame is read.
2. **The sum.** `Asked::work` of every pack is added up. Over `pack_scan_bytes`: the call is refused here.
3. **Round 2, the frames.** Each pack with rows that need their text opens its frames (`Question::look`).

- The packs of a round are asked at once, on the thread of the call and its helpers.
- Between the rounds a call keeps the `Asked` of a pack, up to 1/8 of the limit of the account for all of them.
- A pack whose `Asked` had no room asks its lists again in round 2. The lists give the same frames.

### The best rows by time: groups (`Want::Top`)

For `search_query`: the newest or the oldest spans, with or without a cursor.

1. The packs are sorted by the best time of their live rows, then by their id. The times come from the
   documents, not from the pack file.
2. A pack whose every live row is before the cursor is not asked.
3. The first group is 4 packs. Each next group is twice as large, to 32.
4. A group is asked at once. Each pack starts with the ranks that were kept when its group began.
5. In a pack: the lists first. The sure rows are in the answer. Then the frames from the best time on.
6. A frame is opened only while its best time is not worse than the worst kept rank, and when `limit` ranks
   are kept. A frame that lies before the cursor is left closed.
7. After a group the best `limit` ranks of all its packs are kept.
8. The next group is asked only while its first pack can have a row as good as the worst kept rank.

**The answer is a superset of the rows of the page.** The collector of the list (`TopByTime`) ranks the
documents by time and ids and cuts the page. So a row too many costs nothing but its bit.

**Ties.** Rows at one time are ordered by their ids, which the packs do not know. So "worse" is always strict,
and a row at the time of the cursor is in the answer and is not counted as kept.

**A page of more than 8,192 rows** (`TOP_MOST`) asks every pack, as a count does. The kept ranks are memory.

### The same frames in every run

The stop rule of the gate: a refusal must not depend on the threads. These hold in the code:

- The groups come from the times of the live rows. Each pack uses the ranks of its group's start.
- The rows of the live part are never given to the pack part (see "The live part at the same time").
- The room for the sets of a question is a fixed number for a pack (`SETS`, 128 sets), reserved first.
- Little memory changes how many packs are in work at once. It never changes a set, a frame or a refusal.

The property test compares the frames and the plain bytes of every list: 1 thread, 1 to 8 threads in another
order, and an account with room for one pack. They are equal.

**One limit of this rule.** The best time of a pack comes from its live documents. A merge of segments does not
change it. A delete or an update does, as it changes the answer.

### The live part at the same time (8.7, change b)

- **Every caller but a list of spans:** `Joined::weight` starts the packs on a thread of their own
  (`magpie-pack-ask`) and goes on with the live part. A segment waits for the answer of the packs when it needs it.
- **A list of spans:** `search_query` runs two lists at once: the live part on its own thread, the packs on a
  second one. Each stops early by its own rows. The page is cut from both.
- With no thread to have, the thread of the call asks the packs itself.
- A panic of the thread that asks is an error of the call. Nobody waits for ever.

### Threads

- One thread for each call that asks packs, and helpers: at most 8 for all calls of the process (`MAX_HELPERS`).
- A call takes up to 3 helpers (`Limits::default().threads` less one). With none left it works alone.
- A call in the lane takes no helper.

## The work limit (8.4)

- **The option:** `Options::pack_scan_bytes` (test format only). Start value `PACK_SCAN_BYTES`, 2 GiB.
- **What it counts:** the plain bytes of the frames that one call opens to look at text. Nothing else.
- **A count, a trace list, a delete:** refused after the lists, before a frame opens. The words say the bytes
  needed and the limit.
- **A list of spans:** added up as frames open. Each pack of a group may use what was left when the group began.
  Over it: an error, never the rows found so far.
- **The error** is `Error::InvalidQuery`. It goes through the index as `InvalidArgument("pack-scan-limit: ..")`
  and `From<TantivyError>` makes it an invalid query again (`packs::limit_error`).
- **A replay** of a delete that ran in its first run lifts the limit, next to the word limit (`delete.rs`).
- **A delete over the limit at its first run** is refused, and the log says so. No later open runs it.
- **A read-only store** has the start value: its open takes no option of the packs.

## The memory account (8.6)

One account for all packs of all stores of the process: `packs::account::account()`. A `Lease` is taken before
bytes are allocated, and it drops after the bytes are freed.

### Two parts and a lane

| part | size at the start | who takes from it |
|---|---|---|
| the wide part | the limit less the floor: 80 MiB | every reservation, first |
| the floor | 48 MiB | only the thread that holds the lane |

1. A reservation tries the wide part.
2. With no room, readers of packs that nobody uses go, the one used longest ago first. Then it tries again.
3. Still no room: `take` gives None. It never waits.
4. The worker lets go of all it holds for its pack. It takes the lane and asks the pack again, alone.
5. In the lane every reservation is granted: from the wide part when it has room, else from the floor.

**No deadlock.** A thread waits for the lane only. The holder of the lane waits for nothing: not for memory, not
for the lane, not for a scan. No lock of the account is held over a wait.

**A whole call in the lane.** When the answer of a call has no room in the wide part, the call takes the lane
and keeps it to its end. It asks one pack at a time, with no helper.

**Over the floor.** A reservation in the lane that does not fit the floor is granted and counted (`FORCED`).
The call ends. The count says that the account was over its limit. No test of this gate forces one.

### What is reserved, and when

| what | bytes | held |
|---|---|---|
| the open of a pack | from its footer: packed and plain bytes of start text, directory, tables, blocks, and what the reader makes of them, and 64 KiB | until the open is done |
| the reader of a pack | `Pack::memory` and 4 KiB | while the reader is in memory |
| a pack in work (`Side::new`) | (1 + `working_sets` + 128) sets, the largest page of its lists, 512 KiB | while the pack is asked |
| the starts of its live rows | 8 bytes a row | the same, when a time is needed |
| one frame (`Side::look`) | `frame_memory`, its plain bytes again, 128 bytes a row, 1 MiB of states, 64 KiB | while the frame is looked at |
| the `Asked` of round 1 | `Asked::bytes` | to the end of round 2 |
| the answer of a call | one cut set for each pack, the results of a round, the kept ranks | while the query lives |
| the packs of a segment | 40 bytes for each pack in it | kept for the next call, 4,096 segments at most |

- A set of a pack is `rows / 8` bytes and 32. A cut set ends at the last live row.
- The reader of a pack that was opened in the lane is not kept: the floor is empty when the lane is free.

### What is NOT in the account

- **The frames that a reader of texts keeps** (gate 4, `Frames`): 4 MiB for a call, 32 MiB for an export. They
  have their own bound. The READERS of the packs that they use are in the account.
- **The documents of a segment that match** (`PackWeight::docs`): a set of the index, as every query has.
- **What the index makes** when the packs read a column or run a condition on facts.
- **The context of zstd**, about 100 KB for each thread that unpacks (C code, not seen by the allocator).

### The test doors

- `testing::pack_memory()`: the limit, the floor, bytes held, the most held, 8 counts (`PACK_MEMORY_NAMES`).
- `testing::set_pack_memory(limit, floor)`: for the whole process. Readers that nobody uses go, the counts start
  again.
- `testing::pack_loaded(store)`: readers in memory now, the largest of them, the largest bound of an open.
- `testing::pack_search_counts()` now has 16 counts (`PACK_SEARCH_NAMES`).

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-7-1 | Who makes a list stop early over packs? | The pack part makes its own list by time. The live part makes its own | The frames that open then depend on the packs alone. One list for both would give live rows to the packs while both run |
| D-pack-7-2 | The limit of the account | 128 MiB, of it 48 MiB the floor | Below the table |
| D-pack-7-3 | The groups of a list | 4, 8, 16, 32, 32, ..: by the best time of the live rows, then the pack id | Finding 5 of the review. A fixed size, so the frames do not depend on the threads |
| D-pack-7-4 | The worst kept row inside a group | The one of the group's start, for every pack of the group | Finding 5. A shared one would depend on which thread ends first |
| D-pack-7-5 | Where the work limit sits for a count | Between two rounds: all lists, then the sum, then the frames | Finding 4. With one round, frames of pack 1 open before the lists of pack 2 are read |
| D-pack-7-6 | What is kept between the rounds | The `Asked` of a pack, to 1/8 of the limit for a call. Else the lists are asked again | 200 full packs would keep 25 MiB of SURE and MAY alone |
| D-pack-7-7 | Little memory and "the same in every run" | The sets of a question have a fixed room that is reserved first. Memory changes the number of packs at once, nothing else | Finding 5: with sets that depend on free memory, other frames open and another call is refused |
| D-pack-7-8 | With no room: wait, fail or go on? | Go on alone in the lane, with the floor | A wait can last for ever when long calls hold the room. A failure is not in the design |
| D-pack-7-9 | Does the live part give its rows to the packs? | No | Finding 5: the frames would depend on timing |
| D-pack-7-10 | Which threads | A thread for the call, and 8 helpers for the process | Not the search pool of a store: a pack thread can wait for the lane, and a pool thread must not |
| D-pack-7-11 | Where the limit of the account is set | A test door for the process. No option yet | An option of a store cannot set a number of the process. The options are gate 10 |
| D-pack-7-12 | A list of more than 8,192 rows | Every pack is asked | The kept ranks of each pack of a group would be memory with no use |
| D-pack-7-13 | A long phrase and the pages of the lists (finding 6) | A repeated word is read once. One part reads at most 1,024 pages of the longer lists | 31,972 reads for one word 4,000 times. Over the bound the text says: more frames, the same answer |
| D-pack-7-14 | The first error of several | The error of the first pack in the order of the commit, in the first round or group that failed | The same in every run (as D-pack-6b-6) |
| D-pack-7-15 | The times of a pack for the groups | From the columns of its live documents, kept for each segment and delete number | The commit entry of a pack has no times. Opening 200 packs to sort them would defeat the groups |
| D-pack-7-16 | The work limit of a read-only store | The start value | Its open takes no options. A limit for it is a decision of gate 10 |

### Why 128 MiB and 48 MiB (D-pack-7-2)

**The floor must hold one pack and one frame.** Calculated from the limits of the writer (`SHAPE`, section 5.1),
not measured on such a pack:

| what | bytes |
|---|---|
| the open of a pack with a start text of 4 MiB | about 9 MiB |
| dead rows and starts of 524,288 rows | 4.2 MiB |
| the sets of one question, 170 sets of 64 KiB | 11 MiB |
| a frame of one row of 4 MiB: packed, plain, plain again, states | 13 MiB |
| the answer of a call in the lane: 160 full packs | 10 MiB |

That is 47 MiB. A file at the limits of the FORMAT (3.10: tables of 8 MiB) can need more. Then `FORCED` counts.

**The wide part is 80 MiB.** A reader holds about 4 MB (8.6). Four packs in work take about 28 MiB with their
work. About 13 readers more stay in memory. With 200 packs most readers are opened again for each call.

**OPEN for gate 10:** whether 13 kept readers are enough. No time is measured. The design proposed 128 MiB.

## Facts of the code, for whoever changes it

- **`Open::pack` gives a `Loaded`**, not a `&Pack`. Hold it while you read. It can hold the lane: never keep
  one over a wait, and never open a second pack while you hold one that came from the lane.
- **Enter the phase `Packs`** on a thread that works for the packs, and leave it (`Phase::None`) around reads of
  the index. The allocator test counts by it.
- **A value drops before its lease.** Put the lease last in a struct. The allocator test sees the other order.
- **A new thing that a call keeps for each pack** must be in `answer_room`. The test found 250 bytes for each
  pack that were held before any reservation.
- **Never make the sets of a question depend on free memory.** That changes frames, and so refusals.
- **`PackRows::top` only before the first run.** It makes a new query with a new answer.
- **`Joined`** takes the place of the `BooleanQuery` of gate 6b. A caller that looks into a query for one term
  (`short`, `Words`) sees neither, as before.

## Changes in files of other builders

| file | change | why |
|---|---|---|
| `src/packs.rs` (gate 3) | `Open` has a slot in place of a `OnceLock`; `pack()` gives `Loaded`; `Set::get` gives `&Arc<Open>`; `Set::loaded` | a reader must be able to leave memory |
| `src/pack/search.rs` (gate 6a) | `Asked::bytes`, `Question::working_sets`, `Work::add_all`, `PART_PAGES`, the repeated word | the account, and finding 6 |
| `src/piece_memory.rs` | `Phase::Packs`, `PHASES` 9, `outside` | the allocator of the tests reads the reservation of a phase |
| `src/store.rs` | `Options::pack_scan_bytes`, `PACK_SCAN_BYTES`, `pack_scan` in the three views, five test doors | the work limit |
| `src/store/delete.rs` | three lines next to the word limit of a replay | 8.4, "a replay lifts it" |
| `src/lib.rs` | one line in `From<TantivyError>` | the refusal of the work limit |

**The bindings** name every field of `Options`. With the test format they did not build before this gate
(`pack_after`, review/pack-int2.md). `pack_scan_bytes` is one more such field.

## Tests

`cargo test --release -p magpiedb --features test-next-format --target-dir target/test-feature-test-next-format --test pack_lists --test pack_lists_memory -- --nocapture`
prints every count below. Made-up text only. One cloud machine, 4 CPUs, as root. Counts, no times.

| test | what it holds | counts of one run |
|---|---|---|
| `random_questions_as_lists_have_the_pages_of_the_control` | The random filters of gate 6b as lists: spans in two orders with pages of 1, 4 and 25, with previews, traces in two orders, trace ids, traces by their root. Then again in another order of the packs with 1 to 8 threads, and with an account for one pack: equal pages, equal frames, equal plain bytes | 8 worlds: 288 filters (120 with a row, 9 refused by both), 3,456 lists, 288 again in another order, 96 in a small account |
| `a_list_of_the_newest_rows_stops_before_the_old_packs` | 40 packs in a row of time. A page of 5 asks 4 packs and leaves 36. A word opens no frame. A page of 2 leaves frames of its pack closed. All pages to the end are the list of the control | both orders |
| `a_call_over_the_work_limit_is_refused_and_says_so` | A count is refused before a frame opens, with the bytes it needs. A trace list too. A page of 2 comes. A page of 60 is an error, not a short page. The same words with 1 to 8 threads, 4 orders, a small account | 6 settings |
| `a_delete_by_a_filter_over_the_work_limit_live_and_at_a_replay` | Refused live: nothing deleted, and no later open runs it. Ran live: a replay with a limit of 1 byte deletes the same traces. A log that stops before the outcome: that open decides by its own limit | 4 copies of a store |
| `two_hundred_packs_with_room_for_five` | 200 packs. The wide part holds five opens and the work of a thread. Counts, lists, trace lists and a trace by its id are those of the control | below |
| `a_delete_an_update_and_a_publish_next_to_a_reader` | 3 readers, one on a read-only store, walk lists page by page while a writer replaces packed spans, deletes runs, deletes by a filter and publishes packs. The quiet rows are in every list, once, in their order | 12 rounds of the writer; about 700 lists in one run |
| `a_long_phrase_reads_a_bounded_number_of_pages` | Finding 6: phrases of 2 to 3,001 words on one pack. The counts are right | at most 1,027 pages of lists |
| `the_memory_of_the_packs_is_never_over_its_limit` (`pack_lists_memory.rs`) | The allocator that counts, three accounts, 4 callers at once. Below | |

### 200 packs with room for 5: what the test can say

- The packs of the test are small: a reader holds 1,377 bytes, and an open reserves at most 67,611.
- The wide part is five such opens and 3 MiB for the work of one thread. The floor is 3 MiB.
- One run: 13,524 opens of a pack for 200 packs, 13,473 readers that went for room, 3,054 times the lane.
- The account held at most 5,083,092 bytes of its 6,629,511. Nothing was forced.
- **A limit of this test:** the fixed parts of a pack in work (512 KiB, 1 MiB of states) are larger than five of
  these small readers. So more than five readers can be in memory when no pack is in work.
- With readers of 4 MB that is not so. Such packs are for the data sets of gate 10.

### The allocator that counts

`tests/gate6_support` gives each block the phase of the thread that made it. The readers and the searches of
packs work in the phase `Packs`. Four callers at once: counts, lists, trace lists, a trace by its id.

| account (limit, floor) | threads of a search | most held by the account | most bytes in use | most in use over reserved | lane taken |
|---|---|---|---|---|---|
| 128 MiB, 48 MiB | 1 | 6,528,105 | 241,075 | 4,904 | 0 |
| 128 MiB, 48 MiB | 4 | 10,317,720 | 245,037 | under 0 | 0 |
| 6,646,916, 3 MiB (five opens) | 1 | 5,145,467 | 261,751 | 23,200 | 1,394 |
| 6,646,916, 3 MiB | 4 | 5,288,489 | 225,092 | 4,808 | 4,511 |
| 3 MiB and 64 KiB, 3 MiB (the lane only) | 1 | 1,906,062 | 75,152 | 33,252 | 10,001 |
| 3 MiB and 64 KiB, 3 MiB | 4 | 2,512,729 | 77,092 | 31,673 | 18,916 |

- **Never over the limit:** the account, and the real bytes. Nothing forced.
- **Reserve first:** at the worst moment the bytes in use were 33,252 over the bytes reserved. The test allows
  64 KiB: small things made before their lease (the end of a file for its footer, the list of packs of a call).
- The account reserves far more than is used: the room of a pack in work is a bound, not a count.
- After the store closes the account holds 0 bytes.

## The planted bugs

`python3 crates/core/tests/pack_lists_plant.py out.json`, in a scratch copy, one bug at a time. It runs
`pack_lists` (3 worlds) and `pack_lists_memory`. The result of the last run is below the report.

## Which timed runs gate 10 needs

No time is measured in this gate. These decide numbers that are OPEN:

| run | decides |
|---|---|
| the newest 50 spans with a text, packs on and off, all data sets | the two changes of 8.7 against the rule of gate 0 |
| the same with 200 packs and the account at 128 MiB | D-pack-7-2: readers are opened again for each call. Is the wide part large enough? |
| a count and a trace list with a text, 1 and 4 threads | the two rounds: the lists of a pack are sometimes asked twice |
| each family of the timed run with `pack_scan_bytes` at 2 GiB | 8.4: the largest value with no family over 500 ms |
| a text query on a store of 100 million packed spans | the pass over two columns of a segment that no call saw yet (`At::segment`) |
| a list of spans with a text on a store with no pack match | one more thread for each call: what it costs when the packs have nothing |
| a phrase of 500 words and one of 2,000 | `PART_PAGES`: the bound trades pages for frames |
| a page of 50 with a filter that finds few rows | the groups grow to 32: how many packs a rare text asks before it stops |

## Report

GATE 7 PARTLY ad00be59

**PARTLY because the runs are not all done:** the four whole modes and the planted bugs are still running on
this commit. Nothing that ran has failed but the two known tests of root (below).

### What is built

- Lists of spans that stop early over packs, with cursors, in both orders (8.3).
- A count and a list of traces in two rounds. The work limit of 8.4, live and at a replay.
- The memory account of 8.6, with a value and its reason (D-pack-7-2).
- Change (a) of 8.7 for lists, and change (b).
- Findings 4, 5, 6 and 12 of the review of gate 6a: D-pack-7-3 to 7-9, 7-13, and `pack-design.md` 8.7 and 13.

### Test counts so far

| mode | passed | failed | ignored |
|---|---|---|---|
| `--features test-next-format` | 1,231 | 2 | 63 |
| plain | running | | |
| `--features pieces-off-default` | not run yet | | |
| both features | not run yet | | |

- The 2 failures are `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root
  (`crates/core/AGENTS.md`, "Tests"). This machine runs as root.
- The tests of this gate: 8 in `pack_lists.rs`, 1 in `pack_lists_memory.rs`. All pass.

### The planted bugs so far

11 of 24 ran. All 11 made a test fail. The table comes with the last push.

### What is NOT done

- **No time is measured.** The list of timed runs for gate 10 is above.
- **No public option for the limit of the account.** A test door sets it (D-pack-7-11).
- **The frames that a reader of texts keeps** (gate 4) are not in the account. They have their own bound.
- **The answer of a call in the lane** stays in the floor until its query ends. Many such calls at once can
  force a reservation. No test did.
- **200 packs with readers of 4 MB** were not tried: the test packs are small (see the test).
- **The server, Node and Python** were not run. No query shape changed. With the test format the bindings do
  not build since gate 5 (`review/pack-int2.md`).
- **`python3 docs/agents/check-split.py` says FAIL**, with and without the line that this gate added to
  `crates/core/AGENTS.md`. Not repaired here.
