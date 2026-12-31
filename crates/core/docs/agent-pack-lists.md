# Lists, the work limit and the memory of packs (ANU-157, gate 7)

Read `pack-design.md` first: sections 7, 8 and 13. Then `agent-pack-search.md` (gate 6a) and
`agent-pack-store-search.md` (gate 6b). This page has the facts of the code of gate 7, its decisions, and at its
end the report.

Gate 7 was built in the test format (the feature `test-next-format`). Since the format step (gate 10) packs are in
every build, off by default: the public option `Options::pack_after` makes them.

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
- **A call that ends before the answer** (the live part refused it) tells the thread to stop, and waits until it
  has: at most one pack's lists or one frame on each thread (D-pack-fix78-4).

### Threads

- One thread for each call that asks packs, and helpers: at most 8 for all calls of the process (`MAX_HELPERS`).
- A call takes up to 3 helpers (`Limits::default().threads` less one). With none left it works alone.
- A call in the lane takes no helper.

## The work limit (8.4)

- **The option:** `Options::pack_scan_bytes` (a public option of every build since the format step). Start value `PACK_SCAN_BYTES`, 2 GiB.
- **What it counts:** the plain bytes of the frames that one call opens to look at text. Nothing else.
- **A call with several conditions** (a trace filter) has ONE limit for all of them (D-pack-fix78-3). A condition
  waits for the first round of those that began before it, and has what they left.
- **The words of such a refusal** name the bytes of the conditions up to the first one that is over.
- **A count, a trace list, a delete:** refused after the lists, before a frame opens. The words say the bytes
  needed and the limit.
- **A list of spans:** added up as frames open. Each pack of a group may use what was left when the group began.
  Over it: an error, never the rows found so far.
- **The error** is `Error::InvalidQuery`. It goes through the index as `InvalidArgument("pack-scan-limit: ..")`
  and `From<TantivyError>` makes it an invalid query again (`packs::limit_error`).
- **A replay** of a delete that ran in its first run lifts the limit, next to the word limit (`delete.rs`).
- **A delete over the limit at its first run** is refused, and the log says so. No later open runs it.
- **A read-only store** has the limit of its `Options` (`Store::open` with `read_only`). `Store::open_on` takes
  no options and has the start value.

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
| the open of a pack | from its footer: packed and plain bytes of directory, tables, blocks, and what the reader makes of them, and 64 KiB. The first open: the start text too | until the open is done |
| the reader of a pack | `Pack::memory` and 4 KiB (on `swe` about 70 KB): it has no start text | while the reader is in memory |
| the start text of a pack (`Open::start`) | its packed and plain bytes, then its plain bytes | from the first frame on, until room is needed: start texts go before readers |
| a pack in work (`Side::new`) | (1 + `working_sets` + 128) sets, the largest page of its lists, 512 KiB | while the pack is asked |
| the starts of its live rows | 8 bytes a row | the same, when a time is needed |
| one frame (`Side::look`) | `frame_memory`, its plain bytes again, 128 bytes a row, 1 MiB of states, 64 KiB | while the frame is looked at |
| the `Asked` of round 1 | `Asked::bytes` | to the end of round 2 |
| the answer of a call | one cut set for each pack, the results of a round, the kept ranks | while the query lives. An answer made in the lane: until the lane is free (D-pack-fix78-1) |
| the packs of a segment | about 72 bytes for each pack in it, and its live rows: one bit for each row up to the highest live one (left out with no room, or when it is over 8 bytes for each document) | kept by the store for its next call, one entry for a segment, until the store closes |

- A set of a pack is `rows / 8` bytes and 32. A cut set ends at the last live row.
- The reader of a pack that was opened in the lane is not kept: the floor is empty when the lane is free.

### What is NOT in the account

- **The pack that is made again** (gate 8): its reader and one frame, next to the memory of its writer and its check.
  A store does one such work at a time.
- **The frames that a reader of texts keeps** (gate 4, `Frames`): 4 MiB for a call, 32 MiB for an export. They
  have their own bound. The READERS of the packs that they use are in the account.
- **The documents of a segment that match** (`Found::docs_of`): a set of the index, as every query has.
- **The answer of a call that took the lane:** one such set for each segment with a packed document, for as
  long as its query lives (D-pack-fix78-1).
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
| D-pack-7-15 | The times of a pack for the groups | From the columns of its live documents, kept for each segment at its last delete number (since the repairs: by the store) | The commit entry of a pack has no times. Opening 200 packs to sort them would defeat the groups |
| D-pack-7-16 | The work limit of a read-only store | The start value for `open_on`. `Store::open` read-only takes the option (finding 6 of the review) | `open_on` takes no options. `Store::open` does, and dropped this one without a word |

### The start text has a place of its own (after gate 10)

- **The fault.** An open pack was one piece of 4.26 MB, nearly all start text. The wide part holds about 18 of them. A
  store with more packs opened every pack again at every call, also for a word that is nowhere.
- **The rule.** The lists need no start text. It is read with the first frame, and goes before any reader does.
- **3.11 stays:** the first open of a file still reads the start text once, to find a fault in it.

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

### After the review: the repairs (`review/pack-fixes-78.md`)

| id | the question | taken | why |
|---|---|---|---|
| D-pack-fix78-1 | An answer that outlives the lane (an export that a client still reads) | Before the lane is free it becomes the document sets of the index, and its bytes go back | Finding 2: 1,500 open exports held 18.6 MB with a limit of 7.3 MB. No new refusal, and 40 lines of code |
| D-pack-fix78-2 | Where the kept packs of a segment live | In the packs of ONE store (`Set::kept`), one entry for a segment | Findings 1 and 3: a copy of a store folder has the same segment ids and its own delete numbers |

| D-pack-fix78-3 | The work limit of a call with several conditions | One limit. The conditions take from it in the order in which they began, on the thread of the call | Finding 4: 5 conditions read 5 times the limit. A fixed order gives the same refusal and the same words in every run |
| D-pack-fix78-4 | The thread that asks when its call has ended | The last holder of the query sets a flag and waits for the thread | Finding 5: 67 MB were read after the return. A wait makes "nothing runs after the call" true at the return |
| D-pack-fixw-1 | What goes on of the packs over a switch of the folder | Nothing: the set is opened from no set (`Follow::load`, `switched`) | The review of the whole, M1: two writers from one commit give a segment the same id and delete number, with other deletes (D62). The kept table of the other state left live rows out |
| D-pack-fixw-2 | The same for a store on a bucket (`open_on`) | No change | A bucket has one line of manifests (below). No test could fail |

**What D-pack-fix78-3 costs.** The first rounds of the conditions of one call run one after the other. Each still
asks its packs at once. The frames of an earlier condition and the lists of a later one run together.

**What D-pack-fix78-1 costs.** Such an answer is one bit for each document of each segment that has a packed
document, outside the account. Each run of a query makes one such set anyway.

**What it does not change.** Answers that were paid from the wide part stay there while their queries live.
When they fill it, every later call works alone in the lane, one at a time, until an export closes.

## Facts of the code, for whoever changes it

- **Nothing that outlives the lane may hold bytes of the floor.** `State::floor_held` is 0 with no call at work, and
  `open_exports_hold_no_byte_of_the_floor` (`tests/pack_lists_purge_edges.rs`) holds it.
- **`Found` has two forms:** rows of each pack with a lease, or documents of each segment with none
  (`Found::into_docs`). Read it through `Found::docs_of` only.
- **A condition takes its place** (`At::turn`) where it begins: `PackRows::start`, on the thread of the call. It
  waits for the earlier ones at the top of `ask`, where it holds no lane and no byte. Never wait later.
- **Every end of `ask` tells its need** (`Turn::tell`, or the drop of the `Turn`): a later condition waits for it.
- **The thread that asks has no `Hold`.** Every other copy of a `PackRows` has one. Check `Call::go_on` before each
  pack and each frame of new work.
- **The kept packs of a segment** are in `Set::kept` (`ask::Kept`). `Set::open` carries the table on, as it does
  the counts. Never make it a `static` again.
- **Not over a switch** (D-pack-fixw-1, `tests/pack_switch.rs`). After a switch of the folder a reader opens its set
  with `Set::none()` as the set before: new files, a new table, new counts.
- **A store on a bucket carries the table on** from manifest to manifest (D-pack-fixw-2). That is right while each
  manifest comes from the one before it.
- **Why a bucket has one line.** A writer makes manifest `n + 1` only from manifest `n`, and only when no such
  object is there (`prepare`, `Up::put`). A reader takes the highest number (`newest_after`).
- **The limit of D-pack-fixw-2.** A bucket that a person puts back to an older state, with a reader that stays open
  over it, was not tested. Start the reader again after that.

- **`Open::pack` gives a `Loaded`**, not a `&Pack`. Hold it while you read. It can hold the lane: never keep
  one over a wait, and never open a second pack while you hold one that came from the lane.
- **Enter the phase `Packs`** on a thread that works for the packs, and leave it (`Phase::None`) around reads of
  the index. The allocator test counts by it.
- **A value drops before its lease.** Put the lease last in a struct. The allocator test sees the other order.
- **A new thing that a call keeps for each pack** must be in `answer_room`. The test found 250 bytes for each
  pack that were held before any reservation.
- **Never make the sets of a question depend on free memory.** That changes frames, and so refusals.
- **Work that is not a search takes its reader with `Open::apart`** (D-pack-int3-1), not `Open::pack`: a pack that is
  made again held the lane while it wrote and checked a whole pack. That reader is not in the account.
- **A step of a trace list asks the packs once** (D-pack-int3-3). `Pattern` keeps the query, with its answer, from the
  index part to the check. The bytes of the answer stay reserved for so long.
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

`cargo test --release -p magpiedb --test pack_lists --test pack_lists_memory -- --nocapture`
prints every count below. Made-up text only. One cloud machine, 4 CPUs, as root. Counts, no times.

| test | what it holds | counts of one run |
|---|---|---|
| `random_questions_as_lists_have_the_pages_of_the_control` | The random filters of gate 6b as lists: spans in two orders with pages of 1, 4 and 25, with previews, traces in two orders, trace ids, traces by their root. Then again in another order of the packs with 1 to 8 threads, and with an account for one pack: equal pages, equal frames, equal plain bytes | 8 worlds: 288 filters (120 with a row, 9 refused by both), 3,456 lists, 288 again in another order, 96 in a small account |
| `a_list_of_the_newest_rows_stops_before_the_old_packs` | 40 packs in a row of time. A page of 5 asks 4 packs and leaves 36. A word opens no frame. A page of 2 leaves frames of its pack closed. All pages to the end are the list of the control | both orders |
| `a_call_over_the_work_limit_is_refused_and_says_so` | A count is refused before a frame opens, with the bytes it needs. A trace list too. A page of 2 comes. A page of 60 is an error, not a short page. The same words with 1 to 8 threads, 4 orders, a small account | 6 settings |
| `a_delete_by_a_filter_over_the_work_limit_live_and_at_a_replay` | Refused live: nothing deleted, and no later open runs it. Ran live: a replay with a limit of 1 byte deletes the same traces. A log that stops before the outcome: that open decides by its own limit | 4 copies of a store |
| `rows_at_one_time_come_in_the_order_of_their_ids` | Many spans of many packs and of live runs at one millisecond, the smallest ids in the packs that are asked last. Every page of 1 to 40 rows, both orders, a word, a phrase, a time range. Once with packs of one time each, once with every time in every run | 2 worlds, 84 lists each |
| `two_hundred_packs_with_room_for_five` | 200 packs. The wide part holds five opens and the work of a thread. Counts, lists, trace lists and a trace by its id are those of the control | below |
| `a_delete_an_update_and_a_publish_next_to_a_reader` | 3 readers, one on a read-only store, walk lists page by page while a writer replaces packed spans, deletes runs, deletes by a filter and publishes packs. The quiet rows are in every list, once, in their order | 12 rounds of the writer; about 700 lists in one run |
| `a_long_phrase_reads_a_bounded_number_of_pages` | Finding 6: phrases of 2 to 3,001 words on one pack. The counts are right | at most 1,027 pages of lists |
| `the_memory_of_the_packs_is_never_over_its_limit` (`pack_lists_memory.rs`) | The allocator that counts: three accounts with 4 callers at once, then packs of 6,000 rows. No reader made in the lane stays in memory. Below | |

### 200 packs with room for 5: what the test can say

- The packs of the test are small: a reader holds 1,377 bytes, and an open reserves at most 67,611.
- The wide part is five such opens and 3 MiB for the work of one thread. The floor is 3 MiB.
- One run: 16,913 opens of a pack for 200 packs, 16,902 readers that went for room, 3,183 times the lane.
- The account held at most 5,236,535 bytes of its 6,629,511. Nothing was forced.
- **A limit of this test:** the fixed parts of a pack in work (512 KiB, 1 MiB of states) are larger than five of
  these small readers. So more than five readers can be in memory when no pack is in work.
- With readers of 4 MB that is not so. Such packs are for the data sets of gate 10.

### The allocator that counts

`tests/gate6_support` gives each block the phase of the thread that made it. The readers and the searches of
packs work in the phase `Packs`. Four callers at once: counts, lists, trace lists, a trace by its id.

| account (limit, floor) | threads of a search | most held by the account | most bytes in use | most in use over reserved | lane taken |
|---|---|---|---|---|---|
| 128 MiB, 48 MiB | 1 | 6,623,037 | 261,310 | 16,728 | 0 |
| 128 MiB, 48 MiB | 4 | 10,155,459 | 260,495 | under 0 | 0 |
| 6,646,916, 3 MiB (five opens) | 1 | 5,141,790 | 239,433 | 17,816 | 1,109 |
| 6,646,916, 3 MiB | 4 | 5,297,135 | 211,151 | 5,936 | 4,186 |
| 3 MiB and 64 KiB, 3 MiB (the lane only) | 1 | 1,906,494 | 75,800 | 31,251 | 9,670 |
| 3 MiB and 64 KiB, 3 MiB | 4 | 1,906,494 | 76,173 | 33,149 | 18,762 |

**12 packs of 6,000 rows**, a count of six phrases under an `or`, the start values of the account:

| callers | most held by the account | most bytes in use | most in use over reserved |
|---|---|---|---|
| 1 | 11,864,240 | 2,538,001 | 768 |
| 4 | 27,022,568 | 4,704,885 | under 0 |

- **Never over the limit:** the account, and the real bytes. Nothing forced.
- **Reserve first:** at the worst moment the bytes in use were 33,149 over the bytes reserved. The test allows
  64 KiB: small things made before their lease (the end of a file for its footer, the list of packs of a call).
- **One caller alone** is the sharp case: the unused room of another call cannot hide bytes that were not reserved.
- The account reserves far more than is used: the room of a pack in work is a bound, not a count.
- After the store closes the account holds 0 bytes.

## The planted bugs

`python3 results/pack-gate7/plant-lists.py out.json`, in a scratch copy with a target folder of its own, one
bug at a time. It runs `pack_lists` (2 worlds of the property test) and `pack_lists_memory`. The raw result:
`results/pack-gate7/planted.json`.

**24 bugs, 24 caught.** Three were NOT caught at first. Each got a test, and then ran again:

| bugs | what was missing | the test that came |
|---|---|---|
| 1 to 4 | no rows at one time at the cut of a page or at the cursor | `rows_at_one_time_come_in_the_order_of_their_ids` |
| 15 | nothing asked if a reader made in the lane stays in memory | a check in the memory test, for the account with room in the lane only |
| 24 | the packs of the memory test had few rows, so the kept lists were a few bytes | packs of 6,000 rows, one caller alone |

Short names: R = `random_questions..`, T = `rows_at_one_time..`, E = `a_list_of_the_newest_rows..`, W =
`a_call_over_the_work_limit..`, D = `a_delete_by_a_filter..`, N = `a_delete_an_update_and_a_publish..`, H =
`two_hundred_packs..`, P = `a_long_phrase..`, M = `the_memory_of_the_packs..`.

| # | the bug | file | tests that fail |
|---|---|---|---|
| 1 | a row at the time of the cursor counts as a row after it | `ask` | T |
| 2 | a frame whose best row is as good as the worst kept row is not opened | `ask` | T |
| 3 | the groups stop at a pack whose best row is as good as the worst kept row | `ask` | T |
| 4 | a pack of a group whose best row is as good as the worst kept row is left out | `ask` | T |
| 5 | a pack whose last row is at the time of the cursor is not asked | `ask` | R, T |
| 6 | a frame whose last row is at the time of the cursor is not opened | `ask` | T |
| 7 | the frames of a pack go from new to old also for the oldest rows | `ask` | N, E, R, T, H |
| 8 | a count is never refused by the work limit | `ask` | W, D |
| 9 | a list over the work limit gives the rows that it has | `ask` | W |
| 10 | every row of a pack counts as dead | `ask` | W, N, D, E, R, T, M, H |
| 11 | the rows that the frames of the second round found are forgotten | `ask` | W, D, R, M, H |
| 12 | the answer of a pack is cut before its last live rows | `ask` | W, N, D, E, R, T, M, H |
| 13 | the wide part of the account is the whole limit | `account` | M, H |
| 14 | bytes of the wide part are never given back | `account` | W, R, M, H |
| 15 | a reader that was paid from the floor is kept after the lane | `packs` | M |
| 16 | the open of a pack reserves nothing | `packs` | M, H |
| 17 | a replay of a delete that ran keeps the work limit of its open | `delete` | D |
| 18 | a refusal of the work limit comes out as an error of the index | `lib` | W, D |
| 19 | a list of spans forgets the rows of the packs | `query` | W, N, E, R, T, M, H |
| 20 | the packs are asked for the other end of the list | `query` | W, N, E, R, T, M, H |
| 21 | one part of a text reads any number of pages of the longer lists | `search` | P |
| 22 | a call that needs exactly the work limit is refused | `ask` | D |
| 23 | a word that a part has twice is read for each place | `search` | P |
| 24 | the lists of the second round are kept with no bound | `ask` | M |

**Not planted, and why:** a bug that lets go of a reader that somebody uses. The reader stays alive in the hands
of its user and its bytes stay reserved, so no answer and no count of the account changes. It costs one more open.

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

The report is of gate 7, before the format step (gate 10). Then "the test format" was format 15, the feature
`test-next-format`, and a normal build (format 14) had no packs. Since the format step the normal build is format 15
and has the packs, and every pack test runs in every build.

GATE 7 DONE 2e14aaa6

One cloud machine, 4 CPUs, Linux, as root. Made-up text only. Counts, no times.

### What is built

- Lists of spans that stop early over packs, with cursors, in both orders (8.3).
- A count and a list of traces in two rounds. The work limit of 8.4, live and at a replay.
- The memory account of 8.6, with a value and its reason (D-pack-7-2).
- Change (a) of 8.7 for lists, and change (b).
- Findings 4, 5, 6 and 12 of the review of gate 6a: D-pack-7-3 to 7-9, 7-13, and `pack-design.md` 8.7 and 13.
- The stop rule of the gate: no page differed from the control, no memory over the limit, no call that did not
  end, no refusal that changed with the threads, the order or the memory.

### Test counts of each mode

`cargo test --release --no-fail-fast -p magpiedb -- --test-threads=4`, each mode in a target folder of its own.

| mode | passed | failed | ignored |
|---|---|---|---|
| plain | 1,140 | 2 | 63 |
| `--features pieces-off-default` | 1,140 | 2 | 63 |
| `--features test-next-format` | 1,231 | 2 | 63 |
| `--features pieces-off-default,test-next-format` | 1,231 | 2 | 63 |

- **The 2 failures, in every mode,** are `a_cleanup_that_fails_does_not_hide_the_cause` and
  `check_only_reads_and_every_command_removes_a_leftover` of `tests/upgrade.rs`. They fail for root
  (`crates/core/AGENTS.md`, "Tests"). This machine runs as root.
- **Which commit.** The whole modes ran on `e776bc57` and `c903381c`. The engine code (`crates/core/src`) is the
  same from `e776bc57` to `2e14aaa6`: only tests, pages and the merge of `claude/pack-int2` came after.
- **On `2e14aaa6`** the pack tests of the search and of this gate ran again in both modes with the test format:
  `pack_lists` 8, `pack_lists_memory` 1, `pack_store_search` 9, `pack_delete_not_text` 2, `pack_search` 9,
  `pack_search_control` 14, `pack_docs` 15, `pack_pages` 14. All pass.
- `cargo check --workspace --all-targets`: passes. With `--features test-next-format` it passes without the two
  bindings (`--exclude magpie-node --exclude magpie-python`), as on the base (`review/pack-int2.md`).
- `python3 docs/agents/check-split.py`: OK after the merge of `claude/pack-int2`.

### The planted bugs

24 planted, 24 caught, after three tests were made stronger (the section above). The first run caught 20.

### The merge of `claude/pack-int2`

Merged at `2c94bb2b` (its stage 2), with no conflict. It brought pages for agents, one result file and its
report. No engine code.

### What is NOT done

- **No time is measured.** The list of timed runs for gate 10 is above.
- **No public option for the limit of the account.** A test door sets it (D-pack-7-11).
- **The frames that a reader of texts keeps** (gate 4) are not in the account. They have their own bound.
- **The answer of a call in the lane** stays in the floor until its query ends. Many such calls at once can
  force a reservation (`FORCED`). No test did.
- **200 packs with readers of 4 MB** were not tried: the test packs are small (see the test).
- **A pack at the limits of the format** (3.10) was not asked in the lane. The floor is calculated for the
  packs of the writer (D-pack-7-2).
- **A list of traces does not stop early.** It gives the exact total, so it costs a count (8.3).
- **Each side of a list stops by its own rows only** (D-pack-7-1). So a list can ask more packs than one joined
  list would. What that costs is a question for the timed run.
- **The readers that the account lists** keep an entry of 24 bytes for a pack that left its snapshot, until room
  is next needed.
- **The server, Node and Python** were not run. No query shape changed. With the test format the bindings do
  not build since gate 5 (`review/pack-int2.md`); `pack_scan_bytes` is one more field of `Options` there.
- **No review by another builder yet.**

### What the next gates must know

- **Gate 8 (purge, packs made again):** a pack that is made again has a new file name, so it is a new `Open`
  with a new reader. The kept places of a segment (`At::segment`) are by segment id and delete number: a commit
  that changes no document keeps them, and they hold pack ids, not files.
- **Gate 8:** an empty row of a pack that was made again has no live document, so it is a dead row here and is
  never looked at. No test of this gate has such a pack.
- **Both are held by tests since the join** (`tests/pack_lists_again.rs`, `review/pack-int3.md`).
- **Gate 9 (S3):** the open of a pack reads the end of its file twice: once for the bound of its memory, once in
  `Pack::open`. One read can serve both.
- **Gate 10:** the timed runs above. `pack_scan_bytes` and the limit of the account become public options there.
