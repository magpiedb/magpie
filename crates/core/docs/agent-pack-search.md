# The search inside packs, with no store (ANU-157, gate 6a)

Read `pack-design.md` first: section 8 is the search. Then `agent-pack.md` (the reader). This page has the facts
of the code. No store uses the module. The file format of a store is unchanged.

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
- `fact(pack, filter)`: the rows that meet a condition on facts (`kind`, `userId`, `errorText`, ..).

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
- **D-pack-6-5.** In an `and`, the time range and the facts go first, then the texts. A text sees only the rows
  that are left. With none left, no list is read.
- **D-pack-6-6.** The threads are made for the call (`std::thread::scope`), at most `Limits::threads`. Each takes
  the next pack. The count is a sum, so the order does not change it. Of several errors the one of the first pack
  is given.
- **D-pack-6-7.** The error type is `search::Error`: `Query` (a refusal, the text of the engine) or `Pack` (a
  `Fault`). Gate 6b maps it to the error of the store.
- **D-pack-6-8.** The mask of a frame is not used. It is for a search of needles in bytes, which is not built.
- **D-pack-6-9.** The work is counted, not timed: pages, frames, plain bytes, bytes of text whose words were
  made, rows looked at (`Work`).

## Report

Not written yet: the build is in work.
