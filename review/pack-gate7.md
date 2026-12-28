VERDICT: FIX FIRST

# Review of gate 7 of the tight pack (lists, the work limit, the memory account)

- **Reviewed:** `origin/claude/pack-int2..origin/claude/pack-gate7` (202041b4).
- **Machine:** one cloud machine, 4 CPUs, Linux, as root. Made-up text only. Counts, no times.
- **Tests of this review:** `crates/core/tests/pack_review_gate7.rs` (also `review/pack-gate7-tests.patch`). No product
  code is changed.

## In short

- **The pages are right.** 78,660 pages of random stores and questions were compared with the control. None differed.
- **One wrong answer, and it is not in the paging.** A table kept for the whole process mixes up two copies of one
  store: a count of 0 for 3 rows, an empty list, and a delete by a filter that deletes nothing (finding 1).
- **The account can pass its limit.** Exports that are open at the same time do it (finding 2).
- **Every call ended,** and every failed call gave its bytes back.

| # | class | the finding |
|---|---|---|
| 1 | MUST FIX | two copies of a store in one process: wrong count, wrong page, a delete that misses |
| 2 | MUST FIX | answers that live on after the lane take the account over its limit |
| 3 | SHOULD | the kept packs of segments fill the wide part, and nothing takes them out |
| 4 | SHOULD | the work limit is of one condition, not of one call |
| 5 | SHOULD | the thread that asks the packs goes on after its call was refused |
| 6 | SHOULD | a read-only open ignores `pack_scan_bytes` without a word |
| 7 | SHOULD | nine planted bugs are caught by no test of the gate |
| 8 | LATER | the ranks of one pack can be more bytes than `SMALL` says |
| 9 | LATER | the room for the ranks of every group stays reserved to the end of the call |

To see one: `cargo test --release -p magpiedb --features test-next-format --test pack_review_gate7 <name> -- --nocapture`.
The tests named `finding_*` say what must hold, so they FAIL on this code. The one exception is under finding 9.

## Findings

### 1. MUST FIX: two copies of a store in one process share the kept packs of a segment

- **Where:** `crates/core/src/packs/ask.rs:151` (`SEGMENTS`) and `:212` (the key in `At::segment`).
- **What:** the table is of the process. Its key is (segment id, delete number). A copy of a store folder has the same
  segment ids, and each copy counts its own deletes from the same number.
- **So:** after one delete in each copy, one key names two different sets of live documents. The second store gets the
  packs, the first and last document, and the times of the first store. Live rows outside them are lost.

| test | right | got |
|---|---|---|
| `finding_a_store_and_its_copy_in_one_process`: a count | 3 | 0 |
| the same: a list of spans | a2, a1, a0 | no row |
| the same: `delete_traces` by a filter | 1 run deleted | 0 deleted, its 3 spans are still there, no error |
| `finding_a_store_put_back_from_a_copy`: a count | 3 | 0 |

- **Who meets it:** a server that opens a store and a copy of it, or a process that puts a folder back from a copy and
  goes on. The second test uses one folder and never has two stores open.
- **Limit:** the copies here are made by the file system. `Store::backup` refuses a store with packs until gate 9. After
  gate 9 it will be a door to this too.
- **Proposal A:** keep the table in the store (its reader), not in a `static`. It then also goes when the store closes.
- **Proposal B:** keep the static table, with the segment id alone as the key, and read EVERY document of the segment,
  deleted ones too. A segment never changes, so all copies agree. The ranges and times are then bounds. Two things to
  check: a pack that the commit no longer names must be skipped, not refused; and the stop of a list gets looser.
- Both also help finding 3. I would take A.

### 2. MUST FIX: answers that outlive the lane take the account over its limit

- **Where:** `ask.rs:930` (`answer_room`: the lease of the answer can be of the floor), `account.rs:208` (`from_floor`).
- **What:** only the holder of the lane TAKES bytes of the floor, but `Found` KEEPS them after the lane is free, as long
  as its query lives. An export lives as long as its client reads. So "they are always there" does not hold, and
  each next call is forced.
- **Seen:** `finding_answers_of_the_lane_pass_the_limit`: 6 packs of 10,000 rows, a limit of 7,340,032 bytes, exports
  with a text that stay open.

| | |
|---|---|
| the first forced reservation | with export number 546 |
| held with 1,500 exports open | 17,785,008 bytes |
| the most held | 18,657,644 bytes, 2.5 times the limit |
| forced reservations | 68,772 |

- There is no bound: it grows with every open export. It ends when they are dropped, so it is not for ever.
- **At the start values: calculated, not measured.** The builder's page gives 10 MiB for an answer over 160 full packs.
  Then 8 open exports fill the wide part and about 4 more the floor.
- The builder's report names this risk ("Many such calls at once can force a reservation"). It breaks the promise of the
  gate on a path of a normal user, so I class it as MUST FIX.
- **Proposal:** never pay an answer that outlives the lane from the floor. For example, turn the answer into the document
  sets of the index and free it before the lane goes, or refuse a new export with a clear error when the wide part has no
  room for its answer. A test with many open exports must hold `FORCED` at 0.

### 3. SHOULD: the kept packs of segments fill the wide part, and nothing takes them out

- **Where:** `ask.rs:153` (`KEPT_SEGMENTS`) and `:244` (the lease of an entry). `evict` knows readers of packs only.
- **What:** each commit that deletes or replaces a packed span makes a new delete number, so a new entry. Old entries
  stay, also after the store has closed. They go only when the table has 4,096 entries. With no room left no entry is
  added, so the table never gets there.
- **Then** every later call of every store of the process works alone in the lane, until a restart. Answers stay right.
- **Seen:** `finding_the_kept_segments_fill_the_account`, 60 packs, one replaced span for each commit:

| | bytes held |
|---|---|
| after 0, 45, 90, 135 commits | 8,893; 122,173; 230,080; 305,920 |
| after the store has closed | 305,920 of a wide part of 307,200 |

- **At the start values: calculated.** An entry is 40 bytes for each pack and 128. With 200 packs 4,096 entries are 33 MB
  of the 80 MiB. From about 510 packs in a segment the table fills all of it.
- **Proposal:** proposal A of finding 1, and one entry for each segment: a new delete number replaces the old entry.

### 4. SHOULD: the work limit is of one condition, not of one call

- **Where:** `ask.rs:965` (`need > self.call.scan`). A `Call` is one `PackRows`, and every condition of a trace filter
  has its own (`query.rs`, `build` in `plan_filter`; `contracts.rs:1193`; `steps.rs`).
- **What 8.4 says:** "the plain bytes of the pack frames that ONE call must open".
- **Seen:** `finding_the_work_limit_is_of_one_condition_not_of_one_call`: a limit of 4,364 bytes, a trace list with 5
  conditions in `anySpan`. It read 21,820 plain bytes and was not refused.
- **So** a filter of N conditions costs N times 2 GiB at the start value. It is the same in every run.
- **Proposal:** one budget for a call, made next to `At` and shared by its `PackRows`. With several of them the refusal
  must come from sums in a fixed order. Or say in 8.4 and in the option that the limit is for each condition.

### 5. SHOULD: the thread that asks the packs goes on after its call was refused

- **Where:** `ask.rs:682` (`start`) and `:1141`. The thread is not joined, and nothing tells it to stop.
- **Seen:** `finding_the_pack_thread_outlives_a_refused_call`. The live part refuses a `contains` (too many words):

| | at the return | 3 s later |
|---|---|---|
| frames opened | 0 | 707 |
| plain bytes read | 0 | 67,181,073 |

- **So** a client that repeats a refused call starts one more thread each time, each with up to 2 GiB of work and its
  part of the account. "One thread for each call" is then no bound.
- A list of spans is not affected: `search_query` joins its thread.
- **Proposal:** a flag in the `Call` that is set when the last `PackWeight` drops. `each` looks at it before each pack, and
  `looked` and `topped` before each frame.

### 6. SHOULD: a read-only open ignores `pack_scan_bytes`

- **Where:** `crates/core/src/store.rs:6987`.
- **What:** D-pack-7-16 says that the open of a read-only store takes no options. `Store::open` with `read_only: true`
  does take `Options`, and drops this one without a word.
- **Seen:** `finding_a_read_only_open_ignores_the_work_limit`. With a limit of 1 byte the writer refuses the count and the
  read-only store answers it.
- **Proposal:** pass the number from `Store::open` to `read_only`. `open_on` keeps the start value.

### 7. SHOULD: what the tests of the gate do not hold

From the planted bugs below. The tests I would add first:

- **The limit after a replay (bug 7).** With `pack_scan` left lifted, every later delete has no limit. After the
  replay of a delete that ran, a delete over the limit must be refused in the same open.
- **A panic of the thread that asks (bug 6).** With this bug a call waits for ever. It needs a test door that panics.
- **A pack with several ranges or in two segments (bugs 8 and 9).** No test has one, and mine have none either: in a
  merged segment each pack was one unbroken range. The code for it reads right. It was never run by a list.
- **A page of more than 8,192 rows with more than 8,192 rows (bug 10).** The gate's test has 240 rows.
- **The first of several errors (bug 3)** and **the room for the working sets (bug 12).**

### 8. LATER: the ranks of one pack can be more bytes than `SMALL`

- **Where:** `ask.rs:830` (`ranks.push(r)` in `topped`) and `:96`.
- **What:** `ranks` is cut to the limit only at the end. When the rows of a pack rise in time and the newest are asked,
  every sure row goes in: 8 bytes a row, up to 4 MiB for 524,288 rows, and more while the list grows. `SMALL` is 512 KiB.
- **From reading, not measured.** The unused room of the 128 sets most often covers it, so I saw no byte over.
- **Proposal:** take the ranks from the heap at the end, or cut the list when it has twice the limit.

### 9. LATER: the ranks of every group stay reserved to the end of the call

- **Where:** `groups`, `answer_room(.., (group.len() + 2) * limit * 8 ..)`. Each group adds this and none is given back.
- **Seen:** `finding_large_pages_at_the_start_values`: 200 small packs, a page of 8,000, a word that few rows have. One
  call held up to 17,875,528 bytes. With 32, 64 and 128 callers the most held was 100,758,499 of 134,217,728, and
  nothing was forced. This test PASSES.
- **So** about five such calls send the others to the lane. **Proposal:** give back the ranks of a group when it is done.

## What was tried and held

| the attack | the test | counts |
|---|---|---|
| random stores and questions, every page of both orders, pages of 1, 2 to 7 and 30 | `walks_every_page_against_the_control` | below |
| 8 callers at once, three small accounts, a watch of 120 s, the counting allocator | `eight_callers_with_a_small_account_all_end` | 1,152 rounds of 5 calls in each mode, all ended, nothing forced |
| damaged frames: 720 failed calls from 8 threads, three accounts | `a_damaged_frame_gives_every_lease_back` | 0 bytes held after, one error text |
| 12 packs merged into one segment, times that overlap | `twelve_packs_in_one_segment` | 10 lists |

**The random stores** mix live, packed, dead, replaced, moved in time and deleted rows, and spans written twice. Some have
one time for all rows, some three, 6 or 40. Threads, order and account change at random.

| worlds (`REVIEW7_SEEDS`) | mode | pages |
|---|---|---|
| 100..150 | `test-next-format` | 36,792 |
| 200..230 | with `pieces-off-default` | 21,933 |
| 300..330, with purges (merges) | `test-next-format` | 19,935 |

- In all 78,660 pages of 9,240 lists, and next to them 6,160 trace lists, counts and exports and 110 deletes by a filter.
- Pieces are on in half of the worlds of each mode.

**The memory of the 8 callers:** the real bytes were at most 23,709, and at most 9,903 over the reserved bytes at one
moment (the gate allows 64 KiB). The packs of this test are small.

**From reading, and right:**

- Ties: every comparison with the worst kept row and with the cursor is strict on the right side.
- No wait of two calls for each other: the holder of the lane takes no lock that a waiter holds, and never needs the
  search pool. `Open::pack` lets go of its lock before it waits for the lane.
- `let_go` cannot take a reader that is in use, and a value drops before its lease.
- Both runs of the work limit count the same bytes, and a delete that ran lifts the limit at its replay.

## The planted bugs

14 bugs, none of the builder's 24, one at a time in a scratch copy. "Gate" is `pack_lists` (2 random worlds, as the
builder's script) and `pack_lists_memory`. The nine that got through ran again against `pack_store_search` and the tests
of this review that pass: again none was caught.

| # | the bug | file | gate |
|---|---|---|---|
| 1 | the key of the kept packs has no delete number | `ask` | NOT caught |
| 2 | a list forgets the plain bytes of the groups before | `ask` | caught |
| 3 | of several errors the one of the LAST pack is given | `ask` | NOT caught |
| 4 | a thread that gave the lane back still counts as its holder | `account` | caught |
| 5 | joined bytes of the floor are never given back | `account` | caught |
| 6 | a panic of the thread that asks gives no answer | `ask` | NOT caught |
| 7 | the work limit stays lifted after a replay | `delete` | NOT caught |
| 8 | the times of a pack are those of its last range in a segment | `ask` | NOT caught |
| 9 | the rows of a pack are those of its last segment | `ask` | NOT caught |
| 10 | a page of more than 8,192 rows keeps the best 8,192 | `ask` | NOT caught |
| 11 | the helpers of a call are never given back | `ask` | caught |
| 12 | the working sets of a question are not reserved | `search` | NOT caught |
| 13 | a read-only store has no work limit | `store` | NOT caught |
| 14 | the live part of a list is asked for packed documents too | `query` | caught |

**Bug 1 changes no answer in one store:** a segment only loses documents, so the older entry still holds every live row.
It is the reason why proposal B of finding 1 can work.

## Test counts

`cargo test --release -p magpiedb --features <mode> --test <file> -- --test-threads=4`, passed / failed:

| file | `test-next-format` | `test-next-format,pieces-off-default` |
|---|---|---|
| `pack_lists` | 8 / 0 | 8 / 0 |
| `pack_lists_memory` | 1 / 0 | 1 / 0 |
| `pack_store_search` | 9 / 0 | 9 / 0 |
| `pack_search` | 9 / 0 | 9 / 0 |
| `pack_pages` | 14 / 0 | 14 / 0 |

`pack_review_gate7` has 12 tests: 5 pass (one of them is `finding_large_pages_at_the_start_values`) and 7 fail on this
code, for findings 1 (two tests), 2, 3, 4, 5 and 6.

## Not checked

- No time was measured.
- The start values of the account with large packs: findings 2 and 3 are calculated there.
- A pack whose documents stand in two segments or in several ranges.
- A pack with emptied rows: no code of this branch makes one (gate 8). They should be dead rows.
- A panic inside the search of the packs, and a system that gives no more threads: only read.
- Read-only stores under the random pages, S3, the server, Node, Python.
- The whole suite of the crate, and the builder's 24 planted bugs: not run again.
- The bound of the pages of a long phrase (`PART_PAGES`): read, and run by the gate's own test only.
